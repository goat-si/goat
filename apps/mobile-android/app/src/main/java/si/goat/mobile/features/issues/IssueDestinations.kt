package si.goat.mobile.features.issues

import si.goat.mobile.features.prs.ui.ProvideForgeLinks
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.LiveHostRuntimeRegistry
import si.goat.mobile.features.git.resolveGitSubscriptionRoute
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/** Registers the Forge Issues list, detail and create routes (WEB forge/V1IssuesScreen.tsx, iOS IssuesView.swift). */
internal fun GoatDestinationRegistry.registerIssueDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.Issues) { route -> IssuesRouteScreen(route as GoatRoute.Issues, coreClient) }
    register(GoatRouteName.IssueDetail) { route ->
        val issue = route as GoatRoute.IssueDetail
        ProvideForgeLinks(coreClient, issue.environmentId, issue.projectId) { IssueDetailRouteScreen(issue, coreClient) }
    }
    register(GoatRouteName.IssueCreate) { route -> IssueCreateRouteScreen(route as GoatRoute.IssueCreate, coreClient) }
}

/** Counts issue writes, so a list under a detail or create route reads again when it returns. */
internal object IssuesRefreshSignals {
    private val _writes = MutableStateFlow(0L)
    val writes: StateFlow<Long> = _writes.asStateFlow()

    fun bump() = _writes.update { it + 1L }
}

/** The issue calls of [client]. A client without real hosts answers every call as not attached. */
internal fun issuesHostCallsFor(client: GoatCoreClient): IssuesHostCalls {
    if (client is IssuesHostCalls) return client
    return object : IssuesHostCalls {
        private fun live() = LiveHostRuntimeRegistry.resolve(client)?.let(::LiveIssuesHostCalls)

        override suspend fun searchIssues(environmentId: String, cwd: String, input: IssueSearchInput, threadId: String?) =
            live()?.searchIssues(environmentId, cwd, input, threadId) ?: hostCallNotAttached()

        override suspend fun getIssue(environmentId: String, cwd: String, issue: IssueRef, threadId: String?) =
            live()?.getIssue(environmentId, cwd, issue, threadId) ?: hostCallNotAttached()

        override suspend fun listIssueComments(environmentId: String, cwd: String, issue: IssueRef, page: Int, threadId: String?) =
            live()?.listIssueComments(environmentId, cwd, issue, page, threadId) ?: hostCallNotAttached()

        override suspend fun writeIssue(
            environmentId: String,
            cwd: String,
            issue: IssueRef,
            input: IssueWriteInput,
            expectedAccountId: String?,
            threadId: String?,
        ) = live()?.writeIssue(environmentId, cwd, issue, input, expectedAccountId, threadId) ?: hostCallNotAttached()
    }
}

/** The projects whose folder can have forge issues. */
internal fun issueProjects(catalog: NewTaskCatalog): List<NewTaskProject> =
    catalog.projects.filter { !it.isArchived && !it.isScratch && it.isGitRepo && it.workspaceRoot.isNotBlank() }

/** The project a route names, else the machine's first, else the last one used, else the first. */
internal fun selectIssueProject(
    projects: List<NewTaskProject>,
    catalog: NewTaskCatalog,
    environmentId: String?,
    projectId: String?,
): NewTaskProject? =
    projects.firstOrNull { it.environmentId == environmentId && it.id == projectId }
        ?: projects.firstOrNull { it.environmentId == environmentId && it.ref == catalog.lastProject }
        ?: projects.firstOrNull { it.environmentId == environmentId }
        ?: projects.firstOrNull { it.ref == catalog.lastProject }
        ?: projects.firstOrNull()

/** Host and repository from a grouping key such as "github.com/owner/name". */
internal fun repositoryFromKey(key: String?): Pair<String, String>? {
    val host = key?.substringBefore('/', "").orEmpty()
    val repository = key?.substringAfter('/', "").orEmpty()
    return if ('.' in host && '/' in repository) host to repository else null
}

/**
 * A thread through which the machine of [project] accepts calls about the project's folder. It refuses a folder outside
 * the thread's own, so a worktree thread of the same project does not do.
 */
internal fun issueThreadFor(threads: List<ThreadSummary>, project: NewTaskProject): ThreadSummary? {
    val onMachine = threads.filter { it.environmentId == project.environmentId && !it.isArchived }
    return onMachine.firstOrNull { it.threadCwd == project.workspaceRoot }
        ?: onMachine.firstOrNull { it.threadCwd.isNullOrBlank() && it.workspaceRoot == project.workspaceRoot }
}

/** [asked], spelled as in the new issue's own address: the host compares names case-sensitively, a grouping key does not. */
internal fun createdRepository(issueUrl: String, asked: Pair<String, String>): Pair<String, String> {
    val path = issueUrl.substringAfter("://", "").substringBefore("/issues/", "").removeSuffix("/-")
    val spelled = path.substringAfter('/', "")
    return if (spelled.equals(asked.second, ignoreCase = true)) asked.first to spelled else asked
}

@Composable
private fun rememberIssuesViewModel(
    coreClient: GoatCoreClient,
    project: NewTaskProject,
    repository: Pair<String, String>? = null,
): IssuesViewModel {
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    // A machine behind the hub answers issue calls only for one of its threads.
    val threadId = if (resolveGitSubscriptionRoute(coreClient, project.environmentId).second == null) {
        null
    } else {
        issueThreadFor(workspace.threads, project)?.id
    }
    val key = retainedKey("IssuesViewModel", coreClient, project.environmentId, project.id, project.workspaceRoot, threadId, repository)
    return rememberRetained(key) { scope ->
        val calls = issuesHostCallsFor(coreClient)
        IssuesViewModel(
            hostCalls = calls,
            environmentId = project.environmentId,
            cwd = project.workspaceRoot,
            defaultHost = repository?.first ?: "github.com",
            defaultRepository = repository?.second.orEmpty(),
            threadId = threadId,
            scope = scope,
            repositoryLookup = { findRepository(coreClient, calls, project, threadId) },
        )
    }
}

/**
 * The repository of a project with no open issue. A closed issue or a pull request spells its name as the forge does;
 * the project's grouping key is lower case, so it comes last.
 */
private suspend fun findRepository(
    coreClient: GoatCoreClient,
    calls: IssuesHostCalls,
    project: NewTaskProject,
    threadId: String?,
): Pair<String, String>? {
    val closed = calls.searchIssues(project.environmentId, project.workspaceRoot, IssueSearchInput(state = IssueState.CLOSED), threadId)
    (closed as? CoreValueResult.Success)?.value?.items?.firstOrNull()?.let { return it.host to it.repository }
    val pulls = coreClient.listPullRequests(
        project.environmentId,
        PullRequestListInput(state = PullRequestListState.ALL, projectId = project.id, limit = 1),
    )
    (pulls as? CoreValueResult.Success)?.value?.entries?.firstOrNull()?.let { return it.host to it.repository }
    // The live new-task catalog leaves the key out; the project records behind it have it.
    val record = LiveHostRuntimeRegistry.resolve(coreClient)?.frames?.projectsForEnvironment(project.environmentId)
        ?.firstOrNull { it.id == project.id }
    return repositoryFromKey(project.repositoryKey ?: record?.repositoryKey)
}

@Composable
private fun IssuesRouteScreen(route: GoatRoute.Issues, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    var environmentId by rememberSaveable(route) { mutableStateOf(route.environmentId) }
    var projectId by rememberSaveable(route) { mutableStateOf(route.projectId) }
    val projects = remember(catalog) { issueProjects(catalog) }
    val project = selectIssueProject(projects, catalog, environmentId, projectId)
    if (project == null) {
        IssuesUnavailableScreen(onNavigateBack = { navigator.goBack() }, onShowPullRequests = { navigator.showPullRequests() })
        return
    }
    val viewModel = rememberIssuesViewModel(coreClient, project)
    val writes by IssuesRefreshSignals.writes.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel, writes) { viewModel.reloadAfterWrite(writes) }
    IssuesScreen(
        viewModel = viewModel,
        projects = projects,
        project = project,
        onSelectProject = { next ->
            environmentId = next.environmentId
            projectId = next.id
        },
        onNavigateBack = { navigator.goBack() },
        onShowPullRequests = { navigator.showPullRequests() },
        onOpenIssue = { issue ->
            navigator.push(GoatRoute.IssueDetail(project.environmentId, project.id, issue.host, issue.repository, issue.number))
        },
        onCreateIssue = { listed ->
            navigator.push(GoatRoute.IssueCreate(project.environmentId, project.id, listed?.host, listed?.repository))
        },
    )
}

@Composable
private fun IssueDetailRouteScreen(route: GoatRoute.IssueDetail, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val project = rememberRouteProject(coreClient, route.environmentId, route.projectId)
    if (project == null) {
        IssuesUnavailableScreen(onNavigateBack = { navigator.goBack() })
        return
    }
    val viewModel = rememberIssuesViewModel(coreClient, project, route.host to route.repository)
    val issue = IssueRef(route.host, route.repository, route.number)
    LaunchedEffect(viewModel, issue) { if (viewModel.uiState.value.selectedDetail?.ref != issue) viewModel.openIssue(issue) }
    val commentKey = "issue:${route.environmentId}:${route.host}/${route.repository}#${route.number}"
    IssueDetailScreen(viewModel = viewModel, commentKey = commentKey, onRetry = { viewModel.openIssue(issue) }, onNavigateBack = { navigator.goBack() })
}

@Composable
private fun IssueCreateRouteScreen(route: GoatRoute.IssueCreate, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val project = rememberRouteProject(coreClient, route.environmentId, route.projectId)
    if (project == null) {
        IssuesUnavailableScreen(onNavigateBack = { navigator.goBack() })
        return
    }
    val listed = route.host?.let { host -> route.repository?.let { host to it } }
    val viewModel = rememberIssuesViewModel(coreClient, project, listed)
    IssueCreateScreen(
        viewModel = viewModel,
        projectTitle = project.title,
        onNavigateBack = { navigator.goBack() },
        onCreated = { created, repository ->
            if (navigator.topRoute == route) {
                if (created.number > 0) {
                    val (host, name) = createdRepository(created.url, repository)
                    navigator.replace(
                        GoatRoute.IssueDetail(project.environmentId, project.id, host, name, created.number),
                    )
                } else {
                    navigator.goBack()
                }
            }
        },
    )
}

@Composable
private fun rememberRouteProject(coreClient: GoatCoreClient, environmentId: String, projectId: String): NewTaskProject? {
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    return catalog.projects.firstOrNull { it.environmentId == environmentId && it.id == projectId }
}

/** Back to the pull request list this Issues screen was opened from, or in its place when there is none below. */
private fun GoatNavigator.showPullRequests() {
    if (stack.dropLast(1).lastOrNull()?.route is GoatRoute.PullRequests) goBack() else replace(GoatRoute.PullRequests)
}

/** Pull requests | Issues (WEB forge/ForgeListViewSwitch.tsx). */
@Composable
internal fun ForgeListSwitch(showsIssues: Boolean, onSwitch: () -> Unit, modifier: Modifier = Modifier) {
    GoatSegmentedControl(
        options = listOf(stringResource(R.string.pr_title), IssuesStrings.title(currentIssuesLocale())),
        selectedIndex = if (showsIssues) 1 else 0,
        onSelect = { index -> if ((index == 1) != showsIssues) onSwitch() },
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
    )
}

@Composable
internal fun currentIssuesLocale(): Locale {
    val locales = LocalConfiguration.current.locales
    return if (locales.isEmpty) Locale.getDefault() else locales[0]
}
