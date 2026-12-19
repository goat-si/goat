package si.goat.mobile.features.git

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowCircleDown
import androidx.compose.material.icons.rounded.ViewColumn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GitBranchRef
import si.goat.mobile.core.GitHostCalls
import si.goat.mobile.core.GitRefKind
import si.goat.mobile.core.GitThreadStatusSnapshot
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.domainkit.DomainButtonTone
import si.goat.mobile.features.domainkit.DomainHeader
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme

data class GitBranchesUiState(
    val status: GitThreadStatusSnapshot? = null,
    val branches: List<GitBranchRef> = emptyList(),
    val hasLoadedFirstPage: Boolean = false,
    val isLoadingFirstPage: Boolean = true,
    val isFetchingNextPage: Boolean = false,
    val nextCursor: Int? = null,
    val newBranchName: String = "",
    val worktreeBaseBranchOverride: String? = null,
    val worktreeBranchName: String = "",
) {
    val currentBranchLabel: GitText
        get() = (status?.refName ?: status?.threadBranch)?.let(GitText::Raw)
            ?: GitText.Res(R.string.a8_git_detached_head)

    val currentWorktreePath: String?
        get() = status?.cwd

    val worktreeBaseBranch: String
        get() = worktreeBaseBranchOverride
            ?: (status?.refName ?: status?.threadBranch ?: "main")

    val localBranches: List<GitBranchRef>
        get() = branches.filterNot { it.isRemote }

    val branchesLoading: Boolean
        get() = !hasLoadedFirstPage && isLoadingFirstPage && localBranches.isEmpty()

    val canManageBranchRefs: Boolean
        get() = status?.capabilities?.canManageBranchRefs
            ?: status?.capabilities?.canChangeThreadBranch
            ?: true

    val canCreateWorktree: Boolean
        get() = status?.capabilities?.canCreateWorktree ?: canManageBranchRefs

    fun isBranchOccupiedElsewhere(branch: GitBranchRef): Boolean =
        branch.worktreePath != null && branch.worktreePath != currentWorktreePath

    fun branchSubtitle(branch: GitBranchRef): GitText = when {
        branch.worktreePath != null -> {
            if (branch.worktreePath == currentWorktreePath) {
                GitText.Res(R.string.a8_git_branch_checked_out_here)
            } else {
                GitText.Res(R.string.a8_git_branch_checked_out_other)
            }
        }
        branch.isDefault -> GitText.Res(R.string.a8_git_branch_default)
        else -> GitText.Res(R.string.a8_git_branch_local)
    }
}

/**
 * State controller for [GitBranchesDestination] mirroring RN `GitBranchesSheet.tsx` +
 * `usePaginatedBranches` (`state/queries.ts:357-460`) + `useSelectedThreadGitActions`.
 */
class GitBranchesController(
    private val ref: GoatThreadRef,
    private val gitHostCalls: GitHostCalls,
    private val scope: CoroutineScope,
    private val actionStore: GitActionStateStore = GitActionStateStore,
) {
    private val _uiState = MutableStateFlow(GitBranchesUiState())
    val uiState: StateFlow<GitBranchesUiState> = _uiState.asStateFlow()

    private val loadedCursors = mutableSetOf<Int?>()

    fun load() {
        loadedCursors.clear()
        loadedCursors += null
        scope.launch {
            _uiState.update { it.copy(isLoadingFirstPage = true) }
            when (val statusResult = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = false)) {
                is CoreValueResult.Success -> _uiState.update { it.copy(status = statusResult.value) }
                is CoreValueResult.Failure -> actionStore.showError(ref, statusResult.message)
            }
            when (
                val pageResult = gitHostCalls.listGitBranches(
                    environmentId = ref.environmentId,
                    threadId = ref.threadId,
                    cursor = null,
                    limit = 100,
                    refKind = GitRefKind.LOCAL,
                    refresh = false,
                )
            ) {
                is CoreValueResult.Success -> {
                    val page = pageResult.value
                    _uiState.update {
                        it.copy(
                            branches = mergeRefs(emptyList(), page.refs),
                            hasLoadedFirstPage = true,
                            isLoadingFirstPage = false,
                            nextCursor = page.nextCursor,
                        )
                    }
                }
                is CoreValueResult.Failure -> {
                    _uiState.update { it.copy(hasLoadedFirstPage = true, isLoadingFirstPage = false) }
                    actionStore.showError(ref, pageResult.message)
                }
            }
        }
    }

    fun loadNextPage() {
        val cursor = _uiState.value.nextCursor ?: return
        if (_uiState.value.isFetchingNextPage || cursor in loadedCursors) return
        loadedCursors += cursor
        scope.launch {
            _uiState.update { it.copy(isFetchingNextPage = true) }
            when (
                val pageResult = gitHostCalls.listGitBranches(
                    environmentId = ref.environmentId,
                    threadId = ref.threadId,
                    cursor = cursor,
                    limit = 100,
                    refKind = GitRefKind.LOCAL,
                    refresh = false,
                )
            ) {
                is CoreValueResult.Success -> {
                    val page = pageResult.value
                    _uiState.update { current ->
                        current.copy(
                            branches = mergeRefs(current.branches, page.refs),
                            isFetchingNextPage = false,
                            nextCursor = page.nextCursor,
                        )
                    }
                }
                is CoreValueResult.Failure -> {
                    loadedCursors -= cursor
                    _uiState.update { it.copy(isFetchingNextPage = false) }
                    actionStore.showError(ref, pageResult.message)
                }
            }
        }
    }

    fun updateNewBranchName(value: String) {
        _uiState.update { it.copy(newBranchName = value) }
    }

    fun updateWorktreeBaseBranch(value: String) {
        _uiState.update { it.copy(worktreeBaseBranchOverride = value) }
    }

    fun updateWorktreeBranchName(value: String) {
        _uiState.update { it.copy(worktreeBranchName = value) }
    }

    fun createAndCheckoutBranch(isStillFocused: () -> Boolean, onSuccess: () -> Unit) {
        val current = _uiState.value
        if (!current.canManageBranchRefs || actionStore.operationLabelFor(ref) != null) return
        val raw = current.newBranchName.trim()
        if (raw.isEmpty()) return
        val branch = sanitizeFeatureBranchName(raw)
        if (branch.isEmpty()) return
        val deferred = actionStore.runnerFor(ref).createBranch(
            gitHostCalls = gitHostCalls,
            branchName = branch,
            switchRef = true,
        )
        scope.launch {
            val result = deferred.await()
            if (result is CoreValueResult.Success) {
                val updated = result.value.updatedStatus ?: actionStore.latestStatusFor(ref)
                if (updated != null) {
                    _uiState.update { it.copy(status = updated) }
                }
                if (isStillFocused()) {
                    _uiState.update { it.copy(newBranchName = "") }
                    onSuccess()
                }
            }
        }
    }

    fun createWorktree(isStillFocused: () -> Boolean, onSuccess: () -> Unit) {
        val current = _uiState.value
        if (!current.canCreateWorktree || actionStore.operationLabelFor(ref) != null) return
        val baseBranch = current.worktreeBaseBranch.trim()
        val newBranch = current.worktreeBranchName.trim()
        if (baseBranch.isEmpty() || newBranch.isEmpty()) return
        val deferred = actionStore.runnerFor(ref).createWorktree(
            gitHostCalls = gitHostCalls,
            baseBranch = baseBranch,
            newBranch = newBranch,
            hasRunningTurn = current.status?.hasRunningTurn == true,
        )
        scope.launch {
            val result = deferred.await()
            if (result is CoreValueResult.Success) {
                val updated = result.value.updatedStatus ?: actionStore.latestStatusFor(ref)
                if (updated != null) {
                    _uiState.update { it.copy(status = updated) }
                }
                if (isStillFocused()) {
                    _uiState.update { it.copy(worktreeBranchName = "") }
                    onSuccess()
                }
            }
        }
    }

    fun checkoutBranch(branch: GitBranchRef, isStillFocused: () -> Boolean, onSuccess: () -> Unit) {
        val current = _uiState.value
        if (!current.canManageBranchRefs || actionStore.operationLabelFor(ref) != null) return
        if (current.isBranchOccupiedElsewhere(branch)) return
        val deferred = actionStore.runnerFor(ref).switchBranch(
            gitHostCalls = gitHostCalls,
            branchName = branch.name,
        )
        scope.launch {
            val result = deferred.await()
            if (result is CoreValueResult.Success) {
                val updated = result.value.updatedStatus ?: actionStore.latestStatusFor(ref)
                if (updated != null) {
                    _uiState.update { it.copy(status = updated) }
                }
                if (isStillFocused()) onSuccess()
            }
        }
    }

    private fun mergeRefs(existing: List<GitBranchRef>, incoming: List<GitBranchRef>): List<GitBranchRef> {
        val byName = LinkedHashMap<String, GitBranchRef>()
        existing.forEach { byName[it.name] = it }
        incoming.forEach { byName[it.name] = it }
        return byName.values.toList()
    }
}

/**
 * Entry composable for `GoatRoute.GitBranches` — 1:1 port of RN Android `GitBranchesSheet.tsx`.
 */
@Composable
fun GitBranchesDestination(
    route: GoatRoute.GitBranches,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val controller = remember(route.ref, coreClient) {
        GitBranchesController(route.ref, coreClient, scope)
    }
    val uiState by controller.uiState.collectAsState()
    val actionSnapshot by GitActionStateStore.state.collectAsState()

    var active by remember { mutableStateOf(true) }
    DisposableEffect(Unit) {
        active = true
        onDispose { active = false }
    }
    LaunchedEffect(route.ref) { controller.load() }

    val colors = GoatTheme.colors
    val busy = actionSnapshot.operationLabels[route.ref] != null
    val notification = actionSnapshot.notifications[route.ref]
    val newBranchHeading = stringResource(R.string.a8_git_new_branch)

    fun isStillFocused(): Boolean =
        active && (navigator.topRoute == null || navigator.topRoute == route)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card),
    ) {
        DomainHeader(
            title = stringResource(R.string.a8_git_branches_and_worktrees),
            onBack = { navigator.goBack() },
            showBottomBorder = false,
        )

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 8.dp)
                .padding(top = 8.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GitActionFailureCard(
                notification = notification,
                onDismiss = { GitActionStateStore.dismissNotification(route.ref) },
            )

            GitSheetCard {
                Text(
                    text = newBranchHeading,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                GitSheetTextField(
                    value = uiState.newBranchName,
                    onValueChange = controller::updateNewBranchName,
                    placeholder = stringResource(R.string.a8_git_placeholder_new_branch),
                    accessibilityLabel = stringResource(R.string.a8_git_new_branch_name),
                    enabled = !busy,
                )
                GitSheetActionButton(
                    label = stringResource(R.string.a8_git_create_and_checkout),
                    icon = Icons.Rounded.Add,
                    tone = DomainButtonTone.Primary,
                    enabled = uiState.canManageBranchRefs && !busy && uiState.newBranchName.trim().isNotEmpty(),
                    onClick = {
                        controller.createAndCheckoutBranch(
                            isStillFocused = ::isStillFocused,
                            onSuccess = { navigator.goBack() },
                        )
                    },
                )
            }

            GitSheetCard {
                Text(
                    text = stringResource(R.string.a8_git_new_worktree),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                Text(
                    text = stringResource(R.string.a8_git_base_branch),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                GitSheetTextField(
                    value = uiState.worktreeBaseBranch,
                    onValueChange = controller::updateWorktreeBaseBranch,
                    placeholder = stringResource(R.string.a8_git_placeholder_base_branch),
                    accessibilityLabel = stringResource(R.string.a8_git_worktree_base_branch),
                    enabled = !busy,
                )
                Text(
                    text = newBranchHeading,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
                GitSheetTextField(
                    value = uiState.worktreeBranchName,
                    onValueChange = controller::updateWorktreeBranchName,
                    placeholder = stringResource(R.string.a8_git_placeholder_worktree_branch),
                    accessibilityLabel = stringResource(R.string.a8_git_worktree_branch_name),
                    enabled = !busy,
                )
                GitSheetActionButton(
                    label = stringResource(R.string.a8_git_create_worktree),
                    icon = Icons.Rounded.ViewColumn,
                    tone = DomainButtonTone.Primary,
                    enabled = uiState.canCreateWorktree &&
                        !busy &&
                        uiState.worktreeBaseBranch.trim().isNotEmpty() &&
                        uiState.worktreeBranchName.trim().isNotEmpty(),
                    onClick = {
                        controller.createWorktree(
                            isStillFocused = ::isStillFocused,
                            onSuccess = { navigator.goBack() },
                        )
                    },
                )
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = stringResource(R.string.a8_git_existing_branches),
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 4.dp),
                )
                when {
                    uiState.branchesLoading -> {
                        Text(
                            text = stringResource(R.string.a8_git_loading_branches),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                        )
                    }
                    uiState.localBranches.isEmpty() -> {
                        Text(
                            text = stringResource(R.string.a8_git_no_local_branches),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                        )
                    }
                    else -> {
                        uiState.localBranches.forEach { branch ->
                            val occupiedElsewhere = uiState.isBranchOccupiedElsewhere(branch)
                            val rowEnabled = uiState.canManageBranchRefs && !busy && !occupiedElsewhere
                            val subtitle = uiState.branchSubtitle(branch).resolve()
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(20.dp))
                                    .background(if (branch.current) colors.navSelectedIndicator else colors.groupedCard)
                                    .alpha(if (rowEnabled) 1f else 0.45f)
                                    .clickable(enabled = rowEnabled, role = Role.Button) {
                                        controller.checkoutBranch(
                                            branch = branch,
                                            isStillFocused = ::isStillFocused,
                                            onSuccess = { navigator.goBack() },
                                        )
                                    }
                                    .semantics(mergeDescendants = true) { selected = branch.current }
                                    .padding(horizontal = 16.dp, vertical = 12.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = branch.name,
                                    style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                                    color = colors.foreground,
                                )
                                Text(
                                    text = subtitle,
                                    style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                    }
                }

                if (uiState.nextCursor != null) {
                    GitSheetActionButton(
                        label = stringResource(R.string.a8_git_load_more),
                        icon = Icons.Rounded.ArrowCircleDown,
                        tone = DomainButtonTone.Secondary,
                        enabled = !uiState.isFetchingNextPage,
                        loading = uiState.isFetchingNextPage,
                        onClick = controller::loadNextPage,
                    )
                }
            }
        }
    }
}
