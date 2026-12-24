package si.goat.mobile.features.threads.newtask

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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
import androidx.compose.material.icons.rounded.Folder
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.UUID
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * RN `NewTaskProject` (NewTaskRouteScreen.tsx, Stack.tsx:825-829): "Choose project". No project and Folder path
 * start on the selected or first connected machine; a project row starts a draft in it, or, when a draft is
 * right below, moves that draft to it. A prompt link (`goat2://new?prompt=...`) resolves here.
 */
@Composable
fun NewTaskProjectScreen(
    route: GoatRoute.NewTaskProject,
    coreClient: GoatCoreClient,
    store: NewTaskFlowStore,
    threadDrafts: ThreadDraftStore,
) {
    val tr = appCopy()
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val live by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val defaultMachine = rememberDefaultMachineView(route.defaultMachine, live, coreClient)
    val catalog = defaultMachine.applyTo(live)
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    var search by rememberSaveable { mutableStateOf("") }
    var alert by remember { mutableStateOf<NewTaskAlert?>(null) }
    var folderPromptEnvironment by rememberSaveable { mutableStateOf<String?>(null) }

    // RN: the draft right below this card, unless the picker opened for the default machine or a saved draft.
    val draftBelow = navigator.stack.dropLast(1).lastOrNull()?.route
        ?.let { (it as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft }?.draft
        ?.takeIf { !route.defaultMachine && route.params["draftId"] == null }
    val connectedIds = catalog.connectedEnvironments.mapTo(HashSet()) { it.environmentId }
    val chooser = projectChooserScope(catalog, route, draftBelow)
    // The machine being chosen counts as reachable, so its copy of a project is the one picked (RN :413-415).
    chooser.choosingOn?.let { connectedIds += it.environmentId }
    val preferredEnvironmentId = chooser.preferredEnvironmentId
    val startTarget = chooser.startTarget
    val labels = catalog.environments.associate { it.environmentId to it.label }
    val rows = buildProjectPickerRows(chooser.pickable(pickableProjectScopes(catalog)), labels) {
        projectScopeSelectionTarget(it, preferredEnvironmentId, connectedIds).environmentId
    }
    val visibleRows = filterProjectPickerRows(rows, search)
    val addProject = GoatRoute.AddProject(
        chooser.addProjectEnvironmentId?.let { GoatRouteParams(mapOf("environmentId" to it)) } ?: GoatRouteParams.None,
    )
    // RN addProject (NewTaskRouteScreen.tsx:336-351): a phone adds projects only on machines it is paired with, so on
    // a fleet machine (the draft's, or the one being chosen on) Add project says where to do it instead.
    val fleetLabel = newTaskAddProjectFleetLabel(catalog, chooser, draftBelow?.environmentId ?: route.params["draftId"]?.let { store.get(it).project?.environmentId })
    val onAddProject: (() -> Unit)? = when {
        fleetLabel != null -> ({
            alert = NewTaskAlert(
                tr("Add the project on $fleetLabel from a computer"),
                tr("This phone adds projects only on machines it is paired with. Add it on $fleetLabel from GOAT on a computer, or pair this phone with $fleetLabel."),
            )
        })
        catalog.hasReadyEnvironment && navigator.canOpen(GoatRouteName.AddProject) -> ({ navigator.push(addProject) })
        else -> null
    }

    fun selectProject(project: NewTaskProject) {
        if (draftBelow != null) {
            // RN setProject + goBack: the draft below moves to the project; its route keeps the choice.
            store.resetWorkspace(draftBelow.requestId)
            navigator.goBack()
            navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Draft(draftBelow.copy(environmentId = project.environmentId, projectId = project.id))))
            return
        }
        navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(chosenProjectDraft(route, store, project))))
    }

    OpenSuggestedProject(route, defaultMachine, coreClient) {
        // Not once the person left, picked something or is looking for another project.
        if (navigator.topRoute == route && search.isBlank() && folderPromptEnvironment == null) selectProject(it)
    }
    PromptLinkEffect(route, catalog, workspace.threads, PromptLinkTargets(coreClient, store, threadDrafts, navigator)) { alert = it }

    val addProjectLabel = stringResource(R.string.palette_add_project)
    val searchProjectsPlaceholder = stringResource(R.string.library_rn_165511761be2855c)
    val noProjectTitle = stringResource(R.string.threads_no_project)
    val noMatchingProjectsTitle = stringResource(R.string.threads_no_matching_projects)

    Column(Modifier.fillMaxSize().background(colors.screen)) {
        NewTaskScreenHeader(
            title = tr("Choose project"),
            subtitle = chooser.subtitle,
            onBack = { navigator.goBack() },
            actions = listOfNotNull(onAddProject?.let { NewTaskHeaderAction(Icons.Rounded.Add, addProjectLabel, it) }),
            below = {
                GoatSearchField(
                    query = search,
                    placeholder = searchProjectsPlaceholder,
                    onQueryChange = { search = it },
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 4.dp),
                )
            },
        )
        LazyColumn(
            modifier = Modifier.fillMaxSize().navigationBarsPadding(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (defaultMachine is DefaultMachineView.Opening) {
                item("default-machine") {
                    Column(
                        Modifier.fillMaxWidth().padding(32.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        CircularProgressIndicator(color = colors.foregroundMuted, modifier = Modifier.size(24.dp))
                        Text(tr("Opening ${defaultMachine.label}"), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    }
                }
                return@LazyColumn
            }
            (defaultMachine as? DefaultMachineView.Notice)?.let { notice -> item("default-machine") { DefaultMachineNotice(notice) } }
            if (startTarget != null) {
                item("start-locations") {
                    NewTaskGroupedCard {
                        NewTaskNavigationRow(
                            title = noProjectTitle,
                            subtitle = tr("Start in the default folder on ${startTarget.label}"),
                            leading = { Icon(Icons.AutoMirrored.Outlined.Chat, null, tint = colors.foregroundMuted, modifier = Modifier.size(22.dp)) },
                            onClick = { selectProject(noProjectStartLocation(startTarget.environmentId)) },
                        )
                        NewTaskRowDivider()
                        NewTaskNavigationRow(
                            title = tr("Folder path"),
                            subtitle = tr("Start in any folder on ${startTarget.label}"),
                            leading = { Icon(Icons.Outlined.Folder, null, tint = colors.foregroundMuted, modifier = Modifier.size(22.dp)) },
                            onClick = { folderPromptEnvironment = startTarget.environmentId },
                        )
                    }
                }
            }
            when {
                rows.isEmpty() -> item("empty") {
                    ProjectEmptyCard(catalog, startTarget?.label, navigator, onAddProject)
                }
                visibleRows.isEmpty() -> item("no-match") {
                    EmptyMessage(noMatchingProjectsTitle, tr("Try a project name, folder or machine."))
                }
                else -> item("projects") {
                    NewTaskGroupedCard {
                        visibleRows.forEachIndexed { index, row ->
                            if (index > 0) NewTaskRowDivider()
                            NewTaskNavigationRow(
                                title = row.title,
                                subtitle = row.subtitle,
                                leading = { Icon(Icons.Rounded.Folder, null, tint = colors.foregroundMuted, modifier = Modifier.size(22.dp)) },
                                middleTruncateSubtitle = true,
                                onClick = { selectProject(projectScopeSelectionTarget(row.projects, preferredEnvironmentId, connectedIds)) },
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
            title = tr("Folder path"),
            message = tr("Enter a folder on $machine. The thread starts there."),
            placeholder = "~/project",
            confirmLabel = tr("Start here"),
            onConfirm = { raw ->
                when (val normalized = normalizeStartFolderPath(raw)) {
                    is FolderPathResult.Valid -> selectProject(folderStartLocation(environmentId, normalized.path))
                    is FolderPathResult.Invalid -> alert = when (normalized.problem) {
                        FolderPathProblem.EMPTY -> NewTaskAlert(tr("Enter a folder path"), tr("The folder path cannot be empty."))
                        FolderPathProblem.NOT_ABSOLUTE -> NewTaskAlert(tr("Enter a full folder path"), tr("Start with /, ~ or a drive letter such as C:\\."))
                    }
                }
            },
            onDismiss = { folderPromptEnvironment = null },
        )
    }
    alert?.let { NewTaskAlertDialog(it) { alert = null } }
}

@Composable
private fun ProjectEmptyCard(catalog: NewTaskCatalog, startMachine: String?, navigator: GoatNavigator, onAddProject: (() -> Unit)?) {
    val tr = appCopy()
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
            title = if (onMachine) tr("No projects on $startMachine") else empty.title,
            detail = if (onMachine) tr("Start with No project or a folder path, or add a project.") else empty.detail,
        )
        // RN Android: Add new project with a ready machine, else the hub entry (NewTaskRouteScreen.tsx:575-590).
        val (label, action) = if (catalog.hasReadyEnvironment) {
            "Add new project" to onAddProject
        } else {
            val hasHub = catalog.environments.isNotEmpty()
            (if (hasHub) tr("Change hub") else tr("Connect hub")) to
                GoatRoute.ConnectionsNew().takeIf { navigator.canOpen(GoatRouteName.ConnectionsNew) }?.let { route -> { navigator.navigate(route); Unit } }
        }
        if (action != null) {
            Button(
                onClick = action,
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
            ) { Text(label) }
        }
    }
}

@Composable
private fun EmptyMessage(title: String, detail: String) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold), color = colors.foreground, textAlign = TextAlign.Center)
        Text(tr.message(detail), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, textAlign = TextAlign.Center)
    }
}

/** Where a resolved prompt link writes and goes. */
private class PromptLinkTargets(
    val coreClient: GoatCoreClient,
    val store: NewTaskFlowStore,
    val threadDrafts: ThreadDraftStore,
    val navigator: GoatNavigator,
)

/**
 * RN usePromptLinkResolver: once the machines have answered, a `goat2://new?prompt=...` link opens a draft with
 * the prompt, or the pull request's thread, or explains why it cannot. A link is used up by its answer: while no
 * machine can be asked, or when this is cut short, it stays and is tried again.
 */
@Composable
private fun PromptLinkEffect(
    route: GoatRoute.NewTaskProject,
    catalog: NewTaskCatalog,
    threads: List<si.goat.mobile.core.models.ThreadSummary>,
    targets: PromptLinkTargets,
    onAlert: (NewTaskAlert?) -> Unit,
) {
    val tr = appCopy()
    val linkParams = promptLinkParams(route.params.values) ?: return
    var handled by rememberSaveable(linkParams) { mutableStateOf(false) }
    val waiting = promptLinkWaitsForMachines(catalog)
    val reachable = catalog.hasReadyEnvironment
    val scope = rememberCoroutineScope()
    val navigator = targets.navigator
    val noMachine = NewTaskAlert(stringResource(R.string.b23_link_no_machine_title), stringResource(R.string.b23_link_no_machine_detail))
    LaunchedEffect(linkParams, waiting, reachable, handled) {
        if (handled || waiting) return@LaunchedEffect
        suspend fun open(resolution: PromptLinkResolution.OpenDraft) {
            when (val plan = planPullRequestLink(targets.coreClient, catalog, resolution)) {
                is PullRequestLinkPlan.OpenThread -> openLinkedThread(plan, targets, onAlert)
                is PullRequestLinkPlan.OpenDraft -> {
                    val requestId = UUID.randomUUID().toString()
                    plan.prefill(targets.store, requestId)
                    val draft = GoatThreadDraft(requestId, plan.project.environmentId, plan.project.id, defaultMachine = false)
                    navigator.push(GoatRoute.Thread(GoatThreadTarget.Draft(draft)))
                }
            }
        }
        val resolution = resolvePromptLink(linkParams, catalog, threads)
        // Nobody could say whether the repository exists.
        if (!reachable && (resolution is PromptLinkResolution.MissingRepository || resolution is PromptLinkResolution.NoProjectUnavailable)) {
            return@LaunchedEffect onAlert(noMachine)
        }
        onAlert(null)
        when (resolution) {
            is PromptLinkResolution.Refused -> onAlert(NewTaskAlert(tr("Could not open link"), resolution.message))
            is PromptLinkResolution.OpenCachedThread ->
                openLinkedThread(PullRequestLinkPlan.OpenThread(resolution.thread, resolution.prompt), targets, onAlert)
            is PromptLinkResolution.OpenDraft -> open(resolution)
            PromptLinkResolution.NoProjectUnavailable -> onAlert(noMachine)
            is PromptLinkResolution.MissingRepository -> {
                val request = resolution.request
                val withoutProject = (noProjectPromptDraft(catalog, threads, request) as? PromptLinkResolution.OpenDraft)
                    ?.takeIf { request.prompt != null }
                val clone = cloneRoute(resolution, catalog)?.takeIf { navigator.canOpen(GoatRouteName.AddProjectDestination) }
                onAlert(
                    NewTaskAlert(
                        title = tr("You don't have ${resolution.repository.fullName}"),
                        message = null,
                        buttons = listOfNotNull(
                            NewTaskAlertButton(tr("Cancel")),
                            withoutProject?.let { NewTaskAlertButton(tr("Use without project")) { scope.launch { open(it) } } },
                            clone?.let { destination ->
                                NewTaskAlertButton(tr("Clone")) {
                                    val notice = promptLinkCloneNotice(request)
                                    if (notice != null) {
                                        val pushClone = { navigator.push(destination); Unit }
                                        onAlert(
                                            NewTaskAlert(
                                                tr("Prompt from a link"),
                                                notice,
                                                listOf(NewTaskAlertButton("OK") { pushClone() }),
                                                onDismiss = { pushClone() },
                                            ),
                                        )
                                    } else {
                                        navigator.push(destination)
                                    }
                                }
                            },
                        ),
                    ),
                )
            }
        }
        handled = true
    }
}

/**
 * RN openThread + applyLinkedPromptToThreadDraft (prompt-link-actions.ts:16-36): the prompt fills an empty thread
 * draft, an equal one stays, and a different one asks "Replace draft?"; then the thread opens in the chooser's place.
 */
private fun openLinkedThread(plan: PullRequestLinkPlan.OpenThread, targets: PromptLinkTargets, onAlert: (NewTaskAlert) -> Unit) {
    val open = { targets.navigator.replace(GoatRoute.Thread(GoatThreadTarget.Existing(plan.thread))) }
    val prompt = plan.prompt ?: return run { open() }
    val notice = promptLinkNotice(prompt.hiddenCharacters)
    // A bot's chat has its own message box, which takes the prompt beside what is already there.
    if (targets.navigator.opensAsBotChat(plan.thread)) {
        val openBot = { targets.navigator.replace(GoatRoute.Thread(GoatThreadTarget.Existing(plan.thread), prompt.text)) }
        return onAlert(NewTaskAlert("Prompt from a link", notice, listOf(NewTaskAlertButton("OK") { openBot() }), onDismiss = { openBot() }))
    }
    val draftKey = linkedThreadDraftKey(targets.coreClient, plan.thread)
    when (linkedThreadDraftAction(targets.threadDrafts.get(draftKey).draftText, prompt.text)) {
        LinkedThreadDraftAction.FILL -> {
            fillThreadDraft(targets.threadDrafts, draftKey, prompt.text)
            onAlert(NewTaskAlert("Prompt from a link", notice, listOf(NewTaskAlertButton("OK") { open() }), onDismiss = { open() }))
        }
        LinkedThreadDraftAction.KEEP ->
            onAlert(NewTaskAlert("Prompt from a link", notice, listOf(NewTaskAlertButton("OK") { open() }), onDismiss = { open() }))
        LinkedThreadDraftAction.ASK -> onAlert(
            NewTaskAlert(
                title = "Linked prompt ready. Replace draft?",
                message = notice,
                buttons = listOf(
                    NewTaskAlertButton("Keep mine") { open() },
                    NewTaskAlertButton("Replace") { fillThreadDraft(targets.threadDrafts, draftKey, prompt.text); open() },
                ),
                onDismiss = { open() },
            ),
        )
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
