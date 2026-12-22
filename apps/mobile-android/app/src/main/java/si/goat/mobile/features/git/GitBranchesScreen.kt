package si.goat.mobile.features.git

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowCircleDown
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.ViewColumn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

data class GitBranchesUiState(
    val status: GitThreadStatusSnapshot? = null,
    val branches: List<GitBranchRef> = emptyList(),
    val hasLoadedFirstPage: Boolean = false,
    val isLoadingFirstPage: Boolean = true,
    val isRefreshing: Boolean = false,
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

    fun canDeleteBranch(branch: GitBranchRef): Boolean =
        canManageBranchRefs && !branch.current && !branch.isDefault && !branch.isRemote && !isBranchOccupiedElsewhere(branch)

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
    private var loadGeneration = 0L
    private var liveSubscriptionJob: Job? = null
    private var liveBaselineSeeded = false
    private var lastAppliedBranchesByCwd: Map<String, VcsBranchChangedEvent> = emptyMap()

    fun startLiveSubscriptions() {
        if (liveSubscriptionJob?.isActive == true) return
        if (!liveBaselineSeeded) {
            lastAppliedBranchesByCwd = GitLiveSubscriptionStore.branchesByCwd.value
            liveBaselineSeeded = true
        }
        liveSubscriptionJob = scope.launch {
            GitLiveSubscriptionStore.branchesByCwd.collect { byCwd ->
                val previous = lastAppliedBranchesByCwd
                lastAppliedBranchesByCwd = byCwd
                val current = _uiState.value.status ?: return@collect
                val cwd = current.cwd?.trim().takeUnless { it.isNullOrEmpty() } ?: return@collect
                val event = byCwd[cwd] ?: return@collect
                if (event == previous[cwd]) return@collect
                _uiState.update { state ->
                    val st = state.status ?: return@update state
                    state.copy(status = st.copy(refName = event.refName, isRepo = event.isRepo))
                }
            }
        }
    }

    fun stopLiveSubscriptions() {
        liveSubscriptionJob?.cancel()
        liveSubscriptionJob = null
    }

    fun load(refresh: Boolean = false) {
        val gen = ++loadGeneration
        loadedCursors.clear()
        loadedCursors += null
        scope.launch {
            _uiState.update {
                it.copy(
                    isLoadingFirstPage = !refresh && !it.hasLoadedFirstPage,
                    isRefreshing = refresh,
                )
            }
            try {
                when (val statusResult = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = refresh)) {
                    is CoreValueResult.Success -> if (gen == loadGeneration) _uiState.update { it.copy(status = statusResult.value) }
                    is CoreValueResult.Failure -> if (gen == loadGeneration) actionStore.showError(ref, statusResult.message)
                }
                if (gen != loadGeneration) return@launch
                when (
                    val pageResult = gitHostCalls.listGitBranches(
                        environmentId = ref.environmentId,
                        threadId = ref.threadId,
                        cursor = null,
                        limit = 100,
                        refKind = GitRefKind.LOCAL,
                        refresh = refresh,
                    )
                ) {
                    is CoreValueResult.Success -> {
                        if (gen != loadGeneration) return@launch
                        val page = pageResult.value
                        _uiState.update {
                            it.copy(
                                branches = mergeRefs(emptyList(), page.refs),
                                hasLoadedFirstPage = true,
                                isLoadingFirstPage = false,
                                isRefreshing = false,
                                nextCursor = page.nextCursor,
                            )
                        }
                    }
                    is CoreValueResult.Failure -> {
                        if (gen != loadGeneration) return@launch
                        _uiState.update { it.copy(hasLoadedFirstPage = true, isLoadingFirstPage = false, isRefreshing = false) }
                        actionStore.showError(ref, pageResult.message)
                    }
                }
            } finally {
                if (gen == loadGeneration) _uiState.update { if (it.isRefreshing) it.copy(isRefreshing = false) else it }
            }
        }
    }

    fun refresh() {
        if (_uiState.value.isRefreshing) return
        load(refresh = true)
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

    fun deleteBranch(
        branch: GitBranchRef,
        force: Boolean = false,
        onDeleted: (() -> Unit)? = null,
    ) {
        val current = _uiState.value
        if (!current.canDeleteBranch(branch) || actionStore.operationLabelFor(ref) != null) return
        val deferred = actionStore.runnerFor(ref).deleteBranch(
            gitHostCalls = gitHostCalls,
            branchName = branch.name,
            force = force,
        )
        scope.launch {
            val result = deferred.await()
            if (result is CoreValueResult.Success) {
                val updated = result.value.updatedStatus ?: actionStore.latestStatusFor(ref)
                _uiState.update { state ->
                    state.copy(
                        status = updated ?: state.status,
                        branches = state.branches.filterNot { !it.isRemote && it.name == branch.name },
                    )
                }
                onDeleted?.invoke()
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
@OptIn(ExperimentalMaterial3Api::class)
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
    val uiState by controller.uiState.collectAsStateWithLifecycle()
    val actionSnapshot by GitActionStateStore.state.collectAsStateWithLifecycle()

    var active by remember { mutableStateOf(true) }
    DisposableEffect(Unit) {
        active = true
        onDispose { active = false }
    }
    BindGitLiveSubscriptions(
        coreClient = coreClient,
        environmentId = route.ref.environmentId,
        cwd = uiState.status?.cwd,
        threadId = route.ref.threadId,
        active = active,
        onActiveChanged = { liveActive ->
            if (liveActive) controller.startLiveSubscriptions() else controller.stopLiveSubscriptions()
        },
    )
    LaunchedEffect(route.ref) { controller.load() }

    val colors = GoatTheme.colors
    val busy = actionSnapshot.operationLabels[route.ref] != null
    val notification = actionSnapshot.notifications[route.ref]
    val newBranchHeading = stringResource(R.string.a8_git_new_branch)
    var pendingDeleteBranch by remember { mutableStateOf<GitBranchRef?>(null) }
    var forceDeleteBranch by remember { mutableStateOf(false) }

    fun isStillFocused(): Boolean =
        active && (navigator.topRoute == null || navigator.topRoute == route)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card),
    ) {
        GitModalSheetHeader(
            title = stringResource(R.string.a8_git_branches_and_worktrees),
            onClose = { navigator.goBack() },
        )

        PullToRefreshBox(
            isRefreshing = uiState.isRefreshing,
            onRefresh = { if (!busy) controller.refresh() },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp)
                    .padding(top = 8.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
            GitActionFailureCard(
                notification = notification,
                onDismiss = { GitActionStateStore.dismissNotification(route.ref) },
            )

            GitSheetCard {
                GitSheetCardSectionLabel(text = newBranchHeading)
                GitSheetTextField(
                    value = uiState.newBranchName,
                    onValueChange = controller::updateNewBranchName,
                    placeholder = stringResource(R.string.a8_git_placeholder_new_branch),
                    accessibilityLabel = stringResource(R.string.a8_git_new_branch_name),
                    enabled = !busy,
                )
                GitInlineActionButton(
                    label = stringResource(R.string.a8_git_create_and_checkout),
                    icon = Icons.Rounded.Add,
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
                GitSheetCardSectionLabel(text = stringResource(R.string.a8_git_new_worktree))
                GitSheetTextField(
                    value = uiState.worktreeBaseBranch,
                    onValueChange = controller::updateWorktreeBaseBranch,
                    placeholder = stringResource(R.string.a8_git_placeholder_base_branch),
                    accessibilityLabel = stringResource(R.string.a8_git_worktree_base_branch),
                    enabled = !busy,
                )
                GitSheetTextField(
                    value = uiState.worktreeBranchName,
                    onValueChange = controller::updateWorktreeBranchName,
                    placeholder = stringResource(R.string.a8_git_placeholder_worktree_branch),
                    accessibilityLabel = stringResource(R.string.a8_git_worktree_branch_name),
                    enabled = !busy,
                )
                GitInlineActionButton(
                    label = stringResource(R.string.a8_git_create_worktree),
                    icon = Icons.Rounded.ViewColumn,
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
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
                )
                when {
                    uiState.branchesLoading -> {
                        Text(
                            text = stringResource(R.string.a8_git_loading_branches),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp),
                        )
                    }
                    uiState.localBranches.isEmpty() -> {
                        Text(
                            text = stringResource(R.string.a8_git_no_local_branches),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp),
                        )
                    }
                    else -> {
                        uiState.localBranches.forEach { branch ->
                            val occupiedElsewhere = uiState.isBranchOccupiedElsewhere(branch)
                            val rowEnabled = uiState.canManageBranchRefs && !busy && !occupiedElsewhere
                            val canDelete = uiState.canDeleteBranch(branch) && !busy
                            val subtitle = uiState.branchSubtitle(branch).resolve()
                            val deleteLabel = stringResource(R.string.action_delete)
                            Surface(
                                shape = RoundedCornerShape(18.dp),
                                color = if (branch.current) colors.navSelectedIndicator else colors.card,
                                border = BorderStroke(
                                    GoatTokens.BorderWidth,
                                    if (branch.current) colors.foregroundMuted else colors.border,
                                ),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .alpha(if (rowEnabled) 1f else 0.45f)
                                    .semantics { selected = branch.current },
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(
                                        modifier = Modifier
                                            .weight(1f)
                                            .clickable(enabled = rowEnabled, role = Role.Button) {
                                                controller.checkoutBranch(
                                                    branch = branch,
                                                    isStillFocused = ::isStillFocused,
                                                    onSuccess = { navigator.goBack() },
                                                )
                                            }
                                            .padding(horizontal = 16.dp, vertical = 12.dp),
                                        verticalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        Text(
                                            text = branch.name,
                                            style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold),
                                            color = colors.foreground,
                                        )
                                        Text(
                                            text = subtitle,
                                            style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                    if (uiState.canDeleteBranch(branch)) {
                                        IconButton(
                                            onClick = {
                                                forceDeleteBranch = false
                                                pendingDeleteBranch = branch
                                            },
                                            enabled = canDelete,
                                            modifier = Modifier.size(GoatTokens.MinTouchTarget),
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.DeleteOutline,
                                                contentDescription = "$deleteLabel ${branch.name}",
                                                tint = if (canDelete) colors.foregroundMuted else colors.foregroundTertiary,
                                                modifier = Modifier.size(20.dp),
                                            )
                                        }
                                    }
                                }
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

    pendingDeleteBranch?.let { target ->
        AlertDialog(
            onDismissRequest = { pendingDeleteBranch = null },
            containerColor = colors.card,
            title = {
                Text(
                    text = "${stringResource(R.string.action_delete)} ${target.name}",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = target.name,
                        style = GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable(role = Role.Checkbox) { forceDeleteBranch = !forceDeleteBranch },
                    ) {
                        Checkbox(
                            checked = forceDeleteBranch,
                            onCheckedChange = { forceDeleteBranch = it },
                        )
                        Text(
                            text = "Force delete (-D)",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val force = forceDeleteBranch
                        pendingDeleteBranch = null
                        controller.deleteBranch(target, force = force)
                    },
                ) {
                    Text(stringResource(R.string.action_delete), color = colors.danger)
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingDeleteBranch = null }) {
                    Text(stringResource(R.string.action_cancel), color = colors.foregroundMuted)
                }
            },
        )
    }
}
