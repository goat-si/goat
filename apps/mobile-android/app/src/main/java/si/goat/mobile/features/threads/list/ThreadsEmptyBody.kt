package si.goat.mobile.features.threads.list

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatEmptyState
import si.goat.mobile.designsystem.components.GoatEmptyStateVariant
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatThreadListSkeleton
import si.goat.mobile.features.pairing.flow.openAddEnvironment
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * RN empty state body when the Threads tab has no threads at all
 * (`features/home/home-empty-state.ts:18-114`, `HomeScreen.tsx:829-918`).
 *
 * Every destination action goes through [LocalGoatNavigator] and is hidden when its route is not
 * registered/drawable.
 */
@Composable
internal fun ThreadsCatalogEmptyBody(
    catalogInput: ThreadsCatalogEmptyInput,
    projectCount: Int,
    selectedMachineId: String?,
    feedbackMessage: String?,
    onDismissFeedback: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
    /** The connected computer, and whether it is the older side when the two speak no common version. */
    hostName: String? = null,
    isHostOutdated: Boolean = false,
) {
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val emptyState = deriveThreadsEmptyState(catalogInput, projectCount)
    val updateFor = hostName?.takeIf { it.isNotBlank() && emptyState.kind == ThreadsEmptyStateKind.CLIENT_NOT_SUPPORTED }
    val title = when {
        updateFor == null -> localizedCatalogEmptyTitle(emptyState)
        isHostOutdated -> stringResource(R.string.b26_update_host_title, updateFor)
        else -> stringResource(R.string.b26_update_app_title)
    }
    val detail = when {
        updateFor == null -> localizedCatalogEmptyDetail(emptyState)
        isHostOutdated -> stringResource(R.string.b26_update_host_detail, updateFor)
        else -> stringResource(R.string.b26_update_app_detail, updateFor)
    }

    if (emptyState.showSkeleton) {
        Box(
            modifier = modifier
                .fillMaxSize()
                .background(colors.screen),
        ) {
            GoatThreadListSkeleton(title, 6)
        }
        return
    }

    val action = resolveCatalogEmptyAction(
        actionKind = emptyState.actionKind,
        navigator = navigator,
        selectedMachineId = selectedMachineId,
        onRetry = onRetry,
    )

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (feedbackMessage != null) {
                GoatFeedbackBanner(
                    message = feedbackMessage,
                    isWarning = true,
                    onDismiss = onDismissFeedback,
                )
            }
            GoatEmptyState(
                title = title,
                detail = detail,
                variant = GoatEmptyStateVariant.PLAIN,
                actionLabel = action?.label,
                actionIcon = action?.icon,
                onAction = action?.onClick,
            )
        }
    }
}

/**
 * RN filtered-empty body when threads exist overall but none matches the active search, project,
 * or machine scope (`features/home/HomeScreen.tsx:947-990`).
 */
@Composable
internal fun ThreadsFilteredEmptyBody(
    state: ThreadsUiState,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val noProjectLabel = stringResource(R.string.threads_no_project)
    val thisEnvironmentLabel = stringResource(R.string.threads_this_environment)
    val selectedProjectTitle = state.selectedProject?.let { project ->
        if (project.scratch) noProjectLabel else project.label
    }
    val selectedMachineLabel = if (state.selectedMachineId != null) {
        state.selectedMachineLabel ?: thisEnvironmentLabel
    } else {
        null
    }
    val filtered = deriveThreadsFilteredEmptyState(
        searchQuery = state.searchQuery,
        isSearchPending = state.isSearchPending,
        searchFailed = state.searchFailed,
        selectedProjectTitle = selectedProjectTitle,
        selectedMachineLabel = selectedMachineLabel,
    )
    val newThreadAction = if (filtered.offersNewThread) {
        resolveNewThreadNavigatorAction(navigator, state.selectedMachineId)
    } else {
        null
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentAlignment = Alignment.Center,
    ) {
        if (filtered.query != null) {
            ThreadsSearchUnavailableNotice(state.searchUnavailableHosts, Modifier.align(Alignment.TopCenter))
        }
        GoatEmptyState(
            title = localizedFilteredEmptyTitle(filtered),
            detail = localizedFilteredEmptyDetail(filtered),
            variant = GoatEmptyStateVariant.PLAIN,
            actionLabel = if (newThreadAction != null) {
                stringResource(R.string.threads_empty_action_new_thread)
            } else {
                null
            },
            actionIcon = if (newThreadAction != null) Icons.Outlined.Edit else null,
            onAction = newThreadAction,
        )
    }
}

/** Says which machines did not answer a search, so a short result is not read as complete. */
@Composable
internal fun ThreadsSearchUnavailableNotice(hosts: List<String>, modifier: Modifier = Modifier) {
    if (hosts.isEmpty()) return
    val named = hosts.take(MAX_NAMED_HOSTS).joinToString(", ")
    val names = if (hosts.size > MAX_NAMED_HOSTS) stringResource(R.string.b22_list_search_more_hosts, named, hosts.size - MAX_NAMED_HOSTS) else named
    GoatFeedbackBanner(message = stringResource(R.string.b22_list_search_unavailable, names), isWarning = true, modifier = modifier)
}

private const val MAX_NAMED_HOSTS = 3

private data class EmptyActionSlot(
    val label: String,
    val icon: ImageVector,
    val onClick: () -> Unit,
)

@Composable
private fun resolveCatalogEmptyAction(
    actionKind: ThreadsEmptyActionKind?,
    navigator: GoatNavigator,
    selectedMachineId: String?,
    onRetry: () -> Unit,
): EmptyActionSlot? {
    val canPair = navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)
    return when (actionKind) {
        ThreadsEmptyActionKind.PAIR -> if (canPair) {
            EmptyActionSlot(
                label = stringResource(R.string.threads_empty_action_scan_qr),
                icon = Icons.Outlined.QrCodeScanner,
                onClick = { navigator.openAddEnvironment(si.goat.mobile.features.pairing.pairing.ConnectHubIntent.HUB) },
            )
        } else {
            null
        }

        ThreadsEmptyActionKind.MANAGE_MACHINES -> if (canPair) {
            EmptyActionSlot(
                label = stringResource(R.string.threads_empty_action_change_hub),
                icon = Icons.Rounded.Add,
                onClick = { navigator.openAddEnvironment(si.goat.mobile.features.pairing.pairing.ConnectHubIntent.CHANGE_HUB) },
            )
        } else {
            null
        }

        ThreadsEmptyActionKind.RETRY -> EmptyActionSlot(
            label = stringResource(R.string.threads_empty_action_retry),
            icon = Icons.Rounded.Refresh,
            onClick = onRetry,
        )

        ThreadsEmptyActionKind.NEW_THREAD -> {
            val action = resolveNewThreadNavigatorAction(navigator, selectedMachineId)
            if (action != null) {
                EmptyActionSlot(
                    label = stringResource(R.string.threads_empty_action_new_thread),
                    icon = Icons.Outlined.Edit,
                    onClick = action,
                )
            } else {
                null
            }
        }

        null -> null
    }
}

/**
 * RN `handleStartNewTask` (`features/layout/AdaptiveWorkspaceLayout.tsx:547-566`): opens the draft
 * `Thread` route when drawable, else `NewTaskProject`, else hidden.
 */
internal fun resolveNewThreadNavigatorAction(
    navigator: GoatNavigator,
    selectedMachineId: String?,
): (() -> Unit)? {
    val draft = GoatRoute.Thread(
        GoatThreadTarget.Draft(GoatThreadDraft(environmentId = selectedMachineId)),
    )
    return when {
        navigator.canDraw(draft) -> {
            { navigator.selectDetail(draft) }
        }
        navigator.canOpen(GoatRouteName.NewTaskProject) -> {
            { navigator.navigate(GoatRoute.NewTaskProject(defaultMachine = true)) }
        }
        else -> null
    }
}

@Composable
private fun localizedCatalogEmptyTitle(state: ThreadsEmptyState): String = when (state.kind) {
    ThreadsEmptyStateKind.LOADING_ENVIRONMENTS -> stringResource(R.string.threads_empty_loading_envs_title)
    ThreadsEmptyStateKind.CONNECT_YOUR_HUB -> stringResource(R.string.threads_empty_connect_hub_title)
    ThreadsEmptyStateKind.CLIENT_NOT_SUPPORTED -> stringResource(R.string.threads_empty_unsupported_title)
    ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_OFFLINE,
    ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_SAVED,
    -> stringResource(R.string.threads_empty_unavailable_title)
    ThreadsEmptyStateKind.LOADING_THREADS -> stringResource(R.string.threads_empty_loading_threads_title)
    ThreadsEmptyStateKind.CONNECTING_TO_ENVIRONMENT -> stringResource(R.string.threads_empty_connecting_env_title)
    ThreadsEmptyStateKind.NO_PROJECTS_FOUND -> stringResource(R.string.threads_empty_no_projects_title)
    ThreadsEmptyStateKind.NO_THREADS_YET -> stringResource(R.string.threads_empty_no_threads_title)
}

@Composable
private fun localizedCatalogEmptyDetail(state: ThreadsEmptyState): String {
    state.customErrorDetail?.let { return appCopy().phrase(it) }
    return when (state.kind) {
        ThreadsEmptyStateKind.LOADING_ENVIRONMENTS -> stringResource(R.string.threads_empty_loading_envs_detail)
        ThreadsEmptyStateKind.CONNECT_YOUR_HUB -> stringResource(R.string.threads_empty_connect_hub_detail)
        ThreadsEmptyStateKind.CLIENT_NOT_SUPPORTED -> stringResource(R.string.threads_empty_unsupported_detail)
        ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_OFFLINE ->
            stringResource(R.string.threads_empty_unavailable_offline_detail)
        ThreadsEmptyStateKind.ENVIRONMENT_UNAVAILABLE_SAVED ->
            stringResource(R.string.threads_empty_unavailable_saved_detail)
        ThreadsEmptyStateKind.LOADING_THREADS,
        ThreadsEmptyStateKind.CONNECTING_TO_ENVIRONMENT,
        -> stringResource(R.string.threads_empty_loading_catalog_detail)
        ThreadsEmptyStateKind.NO_PROJECTS_FOUND -> stringResource(R.string.threads_empty_no_projects_detail)
        ThreadsEmptyStateKind.NO_THREADS_YET -> stringResource(R.string.threads_empty_no_threads_detail)
    }
}

@Composable
private fun localizedFilteredEmptyTitle(state: ThreadsFilteredEmptyState): String = when (state.kind) {
    ThreadsFilteredEmptyKind.SEARCHING_MESSAGES -> stringResource(R.string.threads_filtered_searching_title)
    ThreadsFilteredEmptyKind.SEARCH_FAILED -> stringResource(R.string.threads_filtered_search_failed_title)
    ThreadsFilteredEmptyKind.NO_RESULTS -> stringResource(R.string.threads_filtered_no_results_title)
    ThreadsFilteredEmptyKind.NO_THREADS_IN_PROJECT,
    ThreadsFilteredEmptyKind.NO_THREADS_IN_ENVIRONMENT,
    -> stringResource(R.string.threads_filtered_no_threads_in_scope, state.scope.orEmpty())
    ThreadsFilteredEmptyKind.NO_THREADS_YET -> stringResource(R.string.threads_empty_no_threads_title)
}

@Composable
private fun localizedFilteredEmptyDetail(state: ThreadsFilteredEmptyState): String = when (state.kind) {
    ThreadsFilteredEmptyKind.SEARCHING_MESSAGES ->
        stringResource(R.string.threads_filtered_searching_detail, state.query.orEmpty())
    ThreadsFilteredEmptyKind.SEARCH_FAILED ->
        stringResource(R.string.threads_filtered_search_failed_detail, state.query.orEmpty())
    ThreadsFilteredEmptyKind.NO_RESULTS ->
        stringResource(R.string.threads_filtered_no_results_detail, state.query.orEmpty())
    ThreadsFilteredEmptyKind.NO_THREADS_IN_PROJECT ->
        stringResource(R.string.threads_filtered_choose_project_detail)
    ThreadsFilteredEmptyKind.NO_THREADS_IN_ENVIRONMENT ->
        stringResource(R.string.threads_filtered_choose_env_detail)
    ThreadsFilteredEmptyKind.NO_THREADS_YET ->
        stringResource(R.string.threads_empty_no_threads_detail)
}
