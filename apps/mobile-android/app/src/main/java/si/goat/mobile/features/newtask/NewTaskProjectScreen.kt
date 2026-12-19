package si.goat.mobile.features.newtask

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Chat
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.UUID
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskCatalog
import si.goat.mobile.core.NewTaskProject
import si.goat.mobile.features.cloudprojects.addproject.newTaskAddProjectRoute
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme

/**
 * RN `NewTaskProject` (NewTaskRouteScreen.tsx, Stack.tsx:825-829): "Choose project". No project and Folder path
 * start on the selected or first connected machine; a project row starts a draft in it, or, when a draft is
 * right below, moves that draft to it. A prompt link (`goat2://new?prompt=...`) resolves here.
 */
@Composable
fun NewTaskProjectScreen(route: GoatRoute.NewTaskProject, coreClient: GoatCoreClient, store: NewTaskFlowStore) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    var search by rememberSaveable { mutableStateOf("") }
    var alert by remember { mutableStateOf<NewTaskAlert?>(null) }
    var folderPromptEnvironment by rememberSaveable { mutableStateOf<String?>(null) }

    // RN: the draft right below this card, unless the picker opened for the default machine or a saved draft.
    val draftBelow = navigator.stack.dropLast(1).lastOrNull()?.route
        ?.let { (it as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft }?.draft
        ?.takeIf { !route.defaultMachine && route.params["draftId"] == null }
    val connectedIds = catalog.connectedEnvironments.mapTo(HashSet()) { it.environmentId }
    val selectedEnvironmentId = draftBelow?.environmentId
        ?: if (route.defaultMachine) catalog.connectedEnvironments.firstOrNull()?.environmentId else null
    val startTarget = catalog.connectedEnvironments.firstOrNull { it.environmentId == selectedEnvironmentId }
        ?: catalog.connectedEnvironments.firstOrNull()
    val labels = catalog.environments.associate { it.environmentId to it.label }
    val rows = buildProjectPickerRows(pickableProjectScopes(catalog), labels) {
        projectScopeSelectionTarget(it, selectedEnvironmentId, connectedIds).environmentId
    }
    val visibleRows = filterProjectPickerRows(rows, search)
    val canAddProject = catalog.hasReadyEnvironment && navigator.canOpen(GoatRouteName.AddProject)
    // N7-505: Add project opens on the machine the new task runs on (RN NewTaskRouteScreen.tsx:313-350).
    val addProjectRoute = newTaskAddProjectRoute(selectedEnvironmentId, draftBelow?.defaultMachine == false, connectedIds)

    fun selectProject(project: NewTaskProject) {
        if (draftBelow != null) {
            // RN setProject + goBack: the draft below moves to the project; its route keeps the choice.
            store.resetWorkspace(draftBelow.requestId)
            navigator.goBack()
            navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Draft(draftBelow.copy(environmentId = project.environmentId, projectId = project.id))))
            return
        }
        navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(environmentId = project.environmentId, projectId = project.id))))
    }

    PromptLinkEffect(route, catalog, workspace.threads, store, navigator) { alert = it }

    Column(Modifier.fillMaxSize().background(colors.screen)) {
        NewTaskScreenHeader(
            title = "Choose project",
            onBack = { navigator.goBack() },
            actions = if (canAddProject) {
                listOf(NewTaskHeaderAction(Icons.Rounded.Add, "Add project") { navigator.push(addProjectRoute) })
            } else {
                emptyList()
            },
            below = {
                GoatSearchField(query = search, placeholder = "Search projects", onQueryChange = { search = it }, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
            },
        )
        LazyColumn(
            modifier = Modifier.fillMaxSize().navigationBarsPadding(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (startTarget != null) {
                item("start-locations") {
                    NewTaskGroupedCard {
                        NewTaskNavigationRow(
                            title = "No project",
                            subtitle = "Start in the default folder on ${startTarget.label}",
                            leading = { Icon(Icons.AutoMirrored.Outlined.Chat, null, tint = colors.foregroundMuted, modifier = Modifier.size(22.dp)) },
                            onClick = { selectProject(noProjectStartLocation(startTarget.environmentId)) },
                        )
                        NewTaskRowDivider()
                        NewTaskNavigationRow(
                            title = "Folder path",
                            subtitle = "Start in any folder on ${startTarget.label}",
                            leading = { Icon(Icons.Outlined.Folder, null, tint = colors.foregroundMuted, modifier = Modifier.size(22.dp)) },
                            onClick = { folderPromptEnvironment = startTarget.environmentId },
                        )
                    }
                }
            }
            when {
                rows.isEmpty() -> item("empty") {
                    ProjectEmptyCard(catalog, startTarget?.label, navigator, addProjectRoute.takeIf { canAddProject })
                }
                visibleRows.isEmpty() -> item("no-match") {
                    EmptyMessage("No matching projects", "Try a project name, folder or machine.")
                }
                else -> item("projects") {
                    NewTaskGroupedCard {
                        visibleRows.forEachIndexed { index, row ->
                            if (index > 0) NewTaskRowDivider()
                            NewTaskNavigationRow(
                                title = row.title,
                                subtitle = row.subtitle,
                                leading = { Icon(Icons.Outlined.Folder, null, tint = colors.foregroundMuted, modifier = Modifier.size(22.dp)) },
                                onClick = { selectProject(projectScopeSelectionTarget(row.projects, selectedEnvironmentId, connectedIds)) },
                            )
                        }
                    }
                }
            }
        }
    }

    folderPromptEnvironment?.let { environmentId ->
        val machine = catalog.environment(environmentId)?.label ?: environmentId
        NewTaskPromptDialog(
            title = "Folder path",
            message = "Enter a folder on $machine. The thread starts there.",
            placeholder = "~/project",
            confirmLabel = "Start here",
            onConfirm = { raw ->
                when (val normalized = normalizeStartFolderPath(raw)) {
                    is FolderPathResult.Valid -> selectProject(folderStartLocation(environmentId, normalized.path))
                    is FolderPathResult.Invalid -> alert = when (normalized.problem) {
                        FolderPathProblem.EMPTY -> NewTaskAlert("Enter a folder path", "The folder path cannot be empty.")
                        FolderPathProblem.NOT_ABSOLUTE -> NewTaskAlert("Enter a full folder path", "Start with /, ~ or a drive letter such as C:\\.")
                    }
                }
            },
            onDismiss = { folderPromptEnvironment = null },
        )
    }
    alert?.let { NewTaskAlertDialog(it) { alert = null } }
}

@Composable
private fun ProjectEmptyCard(catalog: NewTaskCatalog, startMachine: String?, navigator: GoatNavigator, addProject: GoatRoute?) {
    val colors = GoatTheme.colors
    val empty = deriveProjectEmptyState(catalog)
    val onMachine = startMachine != null && !empty.loading
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (empty.loading) CircularProgressIndicator(color = colors.foregroundMuted, modifier = Modifier.size(24.dp))
        EmptyMessage(
            title = if (onMachine) "No projects on $startMachine" else empty.title,
            detail = if (onMachine) "Start with No project or a folder path, or add a project." else empty.detail,
        )
        // RN Android: Add new project with a ready machine, else the hub entry (NewTaskRouteScreen.tsx:575-590).
        val (label, target) = if (catalog.hasReadyEnvironment) {
            "Add new project" to addProject
        } else {
            val hasHub = catalog.environments.isNotEmpty()
            (if (hasHub) "Change hub" else "Connect hub") to
                GoatRoute.ConnectionsNew().takeIf { navigator.canOpen(GoatRouteName.ConnectionsNew) }
        }
        if (target != null) {
            Button(
                onClick = { navigator.navigate(target) },
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
            ) { Text(label) }
        }
    }
}

@Composable
private fun EmptyMessage(title: String, detail: String) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold), color = colors.foreground, textAlign = TextAlign.Center)
        Text(detail, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, textAlign = TextAlign.Center)
    }
}

/**
 * RN usePromptLinkResolver: once the machines have answered, a `goat2://new?prompt=...` link opens a draft with
 * the prompt, or explains why it cannot. It runs once per link.
 */
@Composable
private fun PromptLinkEffect(
    route: GoatRoute.NewTaskProject,
    catalog: NewTaskCatalog,
    threads: List<si.goat.mobile.core.ThreadSummary>,
    store: NewTaskFlowStore,
    navigator: GoatNavigator,
    onAlert: (NewTaskAlert) -> Unit,
) {
    val linkParams = promptLinkParams(route.params.values) ?: return
    var handled by rememberSaveable(linkParams) { mutableStateOf(false) }
    val waiting = catalog.isLoadingConnections ||
        (catalog.environments.any { it.phase == si.goat.mobile.core.NewTaskConnectionPhase.CONNECTING } && !catalog.hasLoadedProjects)
    LaunchedEffect(linkParams, waiting, handled) {
        if (handled || waiting) return@LaunchedEffect
        handled = true
        fun open(resolution: PromptLinkResolution.OpenDraft) {
            val requestId = UUID.randomUUID().toString()
            store.prefill(requestId, resolution.request.prompt?.text.orEmpty(), resolution.request.notice())
            val draft = GoatThreadDraft(requestId, resolution.project.environmentId, resolution.project.id, defaultMachine = false)
            navigator.push(GoatRoute.Thread(GoatThreadTarget.Draft(draft)))
        }
        when (val resolution = resolvePromptLink(linkParams, catalog, threads)) {
            is PromptLinkResolution.Refused -> onAlert(NewTaskAlert("Could not open link", resolution.message))
            is PromptLinkResolution.OpenDraft -> open(resolution)
            PromptLinkResolution.NoProjectUnavailable -> onAlert(
                NewTaskAlert("Could not start without a project", "No connected environment offers threads without a project."),
            )
            is PromptLinkResolution.MissingRepository -> {
                val request = resolution.request
                val withoutProject = (noProjectPromptDraft(catalog, threads, request) as? PromptLinkResolution.OpenDraft)
                    ?.takeIf { request.prompt != null }
                val clone = cloneRoute(resolution, catalog)?.takeIf { navigator.canOpen(GoatRouteName.AddProjectDestination) }
                onAlert(
                    NewTaskAlert(
                        title = "You don't have ${resolution.repository.fullName}",
                        message = null,
                        buttons = listOfNotNull(
                            NewTaskAlertButton("Cancel"),
                            withoutProject?.let { NewTaskAlertButton("Use without project") { open(it) } },
                            clone?.let { NewTaskAlertButton("Clone") { navigator.push(it) } },
                        ),
                    ),
                )
            }
        }
    }
}

/**
 * RN cloneRepository (usePromptLinkResolver.ts:220-256): Add project's destination step with the GitHub URL.
 * The prompt rides along only for a plain link; RN also needs the host's clone tracking, which lane 12G's
 * screen checks before it starts the task.
 */
private fun cloneRoute(resolution: PromptLinkResolution.MissingRepository, catalog: NewTaskCatalog): GoatRoute? {
    val environmentId = catalog.connectedEnvironments.firstOrNull()?.environmentId ?: return null
    val repository = resolution.repository
    val prompt = resolution.request.prompt?.text?.takeIf { resolution.request.pullRequestNumber == null }
    val values = buildMap {
        put("environmentId", environmentId)
        put("remoteUrl", "https://github.com/${repository.fullName}.git")
        put("repositoryTitle", repository.fullName)
        put("repositoryName", repository.name)
        if (prompt != null) put("prompt", prompt)
    }
    return GoatRoute.AddProjectDestination(si.goat.mobile.navigation.GoatRouteParams(values))
}
