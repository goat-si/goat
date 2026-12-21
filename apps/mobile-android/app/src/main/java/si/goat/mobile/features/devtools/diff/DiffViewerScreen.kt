package si.goat.mobile.features.devtools.diff

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.ArrowCircleDown
import androidx.compose.material.icons.rounded.ArrowCircleUp
import androidx.compose.material.icons.rounded.CheckCircleOutline
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.RateReview
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private const val DIFF_GUTTER_AND_PADDING_DP = 108f

internal class DiffViewerDestinationStoreHolder : ViewModel() {
    private val stores = mutableMapOf<String, ViewModelStore>()

    fun storeFor(key: String): ViewModelStore = stores.getOrPut(key) { ViewModelStore() }

    fun clear(key: String) {
        stores.remove(key)?.clear()
    }

    override fun onCleared() {
        stores.values.forEach { it.clear() }
        stores.clear()
        super.onCleared()
    }
}

private fun reviewScopeTitle(scope: DiffScope): String = when (scope) {
    DiffScope.WORKING_TREE -> "Working tree"
    DiffScope.STAGED -> "Staged"
    DiffScope.BRANCH_BASE -> "Branch base"
    DiffScope.TURN -> "Turn"
    DiffScope.COMMIT -> "Commit"
}

private fun reviewWireScopeId(scope: DiffScope): String = when (scope) {
    DiffScope.WORKING_TREE -> "uncommitted"
    DiffScope.STAGED -> "staged"
    DiffScope.BRANCH_BASE -> "branch"
    DiffScope.TURN -> "turn"
    DiffScope.COMMIT -> "commit"
}

private fun compactReviewGitStatus(status: GitThreadStatusSnapshot?): String {
    if (status == null) return "Clean"
    if (!status.isRepo) return "Not a repo"
    val parts = mutableListOf<String>()
    if (status.hasWorkingTreeChanges) {
        parts += "${status.workingTreeFiles.size} changed"
    } else if (status.aheadCount == 0 && status.behindCount == 0) {
        parts += "Clean"
    }
    if (status.aheadCount > 0) parts += "${status.aheadCount} ahead"
    if (status.behindCount > 0) parts += "${status.behindCount} behind"
    if (status.pr?.state == "open") parts += "PR #${status.pr.number}"
    return parts.joinToString(" · ")
}

private fun buildReviewGitControlsMenuItems(
    status: GitThreadStatusSnapshot?,
    commitLabel: String,
    reviewChangesLabel: String,
    moreLabel: String,
    onRefreshReview: () -> Unit,
    onOpenGitOverview: (() -> Unit)?,
): List<GoatMenuItem> {
    val isRepo = status?.isRepo ?: true
    val branchTitle = status?.refName ?: status?.threadBranch ?: "main"
    val hasPrimaryRemote = status?.hasPrimaryRemote ?: false
    val hasUpstream = status?.hasUpstream ?: false
    val hasChanges = status?.hasWorkingTreeChanges ?: false
    val aheadCount = status?.aheadCount ?: 0
    val behindCount = status?.behindCount ?: 0
    val canWrite = status?.capabilities?.canWriteSourceControl ?: true

    val (quickTitle, quickSubtitle, quickIcon, quickEnabled) = when {
        !isRepo -> Quadruple(
            "Git unavailable",
            "This workspace is not a git repository.",
            Icons.AutoMirrored.Rounded.OpenInNew,
            false,
        )
        behindCount > 0 -> Quadruple(
            "Pull",
            if (canWrite) "$behindCount behind" else "This connection cannot change source control.",
            Icons.Rounded.ArrowCircleDown,
            canWrite && onOpenGitOverview != null,
        )
        hasChanges -> Quadruple(
            commitLabel,
            if (canWrite) "${status?.workingTreeFiles?.size ?: 0} changed" else "This connection cannot change source control.",
            Icons.Rounded.CheckCircleOutline,
            canWrite && onOpenGitOverview != null,
        )
        !hasUpstream && !hasPrimaryRemote -> Quadruple(
            "Push",
            "Add an \"origin\" remote before pushing or creating a PR.",
            Icons.AutoMirrored.Rounded.OpenInNew,
            false,
        )
        aheadCount > 0 -> Quadruple(
            "Push",
            if (canWrite) "$aheadCount ahead" else "This connection cannot change source control.",
            Icons.Rounded.ArrowCircleUp,
            canWrite && onOpenGitOverview != null,
        )
        else -> Quadruple(
            "Push",
            "Everything is up to date.",
            Icons.AutoMirrored.Rounded.OpenInNew,
            false,
        )
    }

    return listOf(
        GoatMenuAction(
            id = "git-status",
            title = branchTitle,
            subtitle = compactReviewGitStatus(status),
            icon = Icons.AutoMirrored.Rounded.CallSplit,
            enabled = false,
            onClick = {},
        ),
        GoatMenuAction(
            id = "git-quick-action",
            title = quickTitle,
            subtitle = quickSubtitle,
            icon = quickIcon,
            enabled = quickEnabled,
            onClick = { onOpenGitOverview?.invoke() },
        ),
        GoatMenuAction(
            id = "git-review",
            title = reviewChangesLabel,
            subtitle = "Turn diffs and worktree changes",
            icon = Icons.Rounded.RateReview,
            enabled = isRepo,
            onClick = onRefreshReview,
        ),
        GoatMenuAction(
            id = "git-more",
            title = moreLabel,
            subtitle = "Commit, files, branches",
            icon = Icons.Rounded.MoreHoriz,
            enabled = onOpenGitOverview != null,
            onClick = { onOpenGitOverview?.invoke() },
        ),
    )
}

private data class Quadruple<A, B, C, D>(val first: A, val second: B, val third: C, val fourth: D)

@Composable
fun DiffViewerScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    initialScope: DiffScope = DiffScope.WORKING_TREE,
    modifier: Modifier = Modifier,
    environmentId: String? = null,
    onOpenGitOverview: (() -> Unit)? = null,
    onSubmitReviewComment: ((DiffLineCommentTarget, String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val storeHolder: DiffViewerDestinationStoreHolder = viewModel()
    val destinationKey = "diff:${coreClient::class.java.name}:${environmentId.orEmpty()}:${threadId.orEmpty()}:${initialScope.name}"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            DiffViewerViewModel.factory(
                threadId = threadId,
                initialScope = initialScope,
                coreClient = coreClient,
                environmentId = environmentId,
            ),
        )[DiffViewerViewModel::class.java]
    }
    viewModel.attachClient(coreClient)

    val dismissDestination: () -> Unit = {
        storeHolder.clear(destinationKey)
        onNavigateBack()
    }

    BackHandler(onBack = dismissDestination)

    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val resolvedEnvironmentId = environmentId
        ?: workspace.threads.firstOrNull { it.id == threadId }?.environmentId?.takeIf { it.isNotBlank() }
        ?: workspace.hosts.firstOrNull { it.isActive }?.id
        ?: workspace.hosts.firstOrNull()?.id

    var gitStatus by remember(resolvedEnvironmentId, threadId) { mutableStateOf<GitThreadStatusSnapshot?>(null) }
    var searchVisible by remember { mutableStateOf(false) }
    var showCommentSheet by remember { mutableStateOf(false) }
    var commentTarget by remember { mutableStateOf<DiffLineCommentTarget?>(null) }
    var commentDraft by remember { mutableStateOf("") }

    LaunchedEffect(viewModel) {
        if (state.snapshotState is DiffViewerLoadState.Idle) {
            viewModel.load()
        }
        viewModel.collectInlinePrOutcomes()
    }

    LaunchedEffect(coreClient, resolvedEnvironmentId, threadId) {
        val env = resolvedEnvironmentId
        val tid = threadId
        if (!env.isNullOrBlank() && !tid.isNullOrBlank()) {
            val result = coreClient.loadGitStatus(env, tid, refresh = false)
            if (result is CoreValueResult.Success) {
                gitStatus = result.value
            }
        }
    }

    val snap = state.snapshot
    val headerTitle = reviewScopeTitle(state.selectedScope)
    val additions = snap?.totalAdditions ?: 0
    val deletions = snap?.totalDeletions ?: 0
    val pendingComments = state.reviewComments.size
    val headerSubtitle = buildString {
        append("+$additions · -$deletions")
        if (pendingComments > 0) {
            append(" · $pendingComments comment")
            if (pendingComments != 1) append('s')
        }
    }

    val commitLabel = stringResource(R.string.gitwrite_commit)
    val reviewChangesLabel = stringResource(R.string.palette_review_changes)
    val moreLabel = stringResource(R.string.bot_roster_more)
    val filesGroupTitle = stringResource(R.string.library_rn_cba3e832ece50257)
    val searchFilesLabel = stringResource(R.string.library_bot_67e51fb7f3d0c0c0)
    val addCommentLabel = stringResource(R.string.review_inline_add_comment)
    val refreshLabel = stringResource(R.string.library_rn_eaa6c91a05d95ce7)
    val sectionMenuItems = remember(
        state.selectedScope, state.selectedRunId, state.selectedCommitSha, state.commits,
        state.reviewFilter, searchVisible, snap?.turns, state.selectedFilePath,
        filesGroupTitle, searchFilesLabel, addCommentLabel, refreshLabel,
    ) {
        buildList<GoatMenuItem> {
            add(
                GoatMenuGroup(
                    id = "scopes",
                    inline = true,
                    items = DiffScope.entries.map { scope ->
                        GoatMenuAction(
                            id = "scope:${scope.name}",
                            title = reviewScopeTitle(scope),
                            selected = scope == state.selectedScope,
                            onClick = { viewModel.selectScope(scope) },
                        )
                    },
                ),
            )
            val turns = snap?.turns.orEmpty()
            if (turns.isNotEmpty()) {
                add(
                    GoatMenuGroup(
                        id = "turns",
                        title = "Turns",
                        inline = true,
                        items = turns.mapNotNull { checkpoint ->
                            val runId = checkpoint.runId?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
                            GoatMenuAction(
                                id = "turn:$runId",
                                title = checkpoint.label,
                                selected = state.selectedScope == DiffScope.TURN && state.selectedRunId == runId,
                                onClick = { viewModel.selectTurn(runId) },
                            )
                        },
                    ),
                )
            }
            if (state.commits.isNotEmpty()) {
                add(
                    GoatMenuGroup(
                        id = "commits",
                        title = "Commits",
                        inline = true,
                        items = state.commits.take(10).map { commit ->
                            val label = if (commit.subject.isNotBlank()) {
                                "${commit.shortSha} · ${commit.subject}"
                            } else {
                                commit.shortSha
                            }
                            GoatMenuAction(
                                id = "commit:${commit.sha}",
                                title = label,
                                selected = state.selectedScope == DiffScope.COMMIT && state.selectedCommitSha == commit.sha,
                                onClick = { viewModel.selectCommit(commit.sha) },
                            )
                        },
                    ),
                )
            }
            add(
                GoatMenuGroup(
                    id = "review-filter",
                    title = filesGroupTitle,
                    inline = true,
                    items = DiffReviewFilter.entries.map { filter ->
                        GoatMenuAction(
                            id = "filter:${filter.name}",
                            title = filter.label,
                            selected = filter == state.reviewFilter,
                            onClick = { viewModel.selectReviewFilter(filter) },
                        )
                    },
                ),
            )
            add(
                GoatMenuAction(
                    id = "search-files",
                    title = if (searchVisible) "Hide file search" else searchFilesLabel,
                    icon = Icons.Rounded.Search,
                    onClick = {
                        if (searchVisible) viewModel.updateSearchQuery("")
                        searchVisible = !searchVisible
                    },
                ),
            )
            add(
                GoatMenuAction(
                    id = "add-comment",
                    title = addCommentLabel,
                    icon = Icons.Rounded.RateReview,
                    onClick = {
                        commentTarget = null
                        commentDraft = ""
                        ReviewCommentSelectionStore.set(
                            ActiveReviewCommentSelection(
                                target = null,
                                filePath = state.selectedFilePath,
                                scopeTitle = headerTitle,
                                scopeId = reviewWireScopeId(state.selectedScope),
                            ),
                        )
                        showCommentSheet = true
                    },
                ),
            )
            add(
                GoatMenuAction(
                    id = "refresh",
                    title = refreshLabel,
                    icon = Icons.Rounded.Refresh,
                    onClick = viewModel::load,
                ),
            )
        }
    }

    val gitMenuItems = remember(gitStatus, onOpenGitOverview, commitLabel, reviewChangesLabel, moreLabel) {
        buildReviewGitControlsMenuItems(
            status = gitStatus,
            commitLabel = commitLabel,
            reviewChangesLabel = reviewChangesLabel,
            moreLabel = moreLabel,
            onRefreshReview = viewModel::load,
            onOpenGitOverview = onOpenGitOverview,
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        ReviewScreenHeader(
            title = headerTitle,
            subtitle = headerSubtitle,
            sectionMenuItems = sectionMenuItems,
            gitMenuItems = gitMenuItems,
            onBack = dismissDestination,
        )

        if (searchVisible || state.searchQuery.isNotEmpty()) {
            Column(
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                GoatSearchField(
                    query = state.searchQuery,
                    placeholder = "Filter changed files",
                    onQueryChange = viewModel::updateSearchQuery,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        if (state.actionBannerMessage != null) {
            GoatFeedbackBanner(
                message = state.actionBannerMessage.orEmpty(),
                onDismiss = viewModel::dismissActionBanner,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }

        when (val snapState = state.snapshotState) {
            is DiffViewerLoadState.Idle, is DiffViewerLoadState.Loading -> {
                Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Code,
                        headline = "Loading unified diff",
                        detail = "Reading changed files for ${reviewScopeTitle(state.selectedScope)}.",
                        isLoading = true,
                    )
                }
            }
            is DiffViewerLoadState.Failed -> {
                Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Warning,
                        headline = "Review unavailable",
                        detail = snapState.message,
                        primaryLabel = stringResource(R.string.library_rn_1c79d42e902ff431),
                        onPrimaryClick = viewModel::load,
                    )
                }
            }
            is DiffViewerLoadState.Loaded -> {
                val loadedSnap = snapState.snapshot
                if (loadedSnap.files.isEmpty()) {
                    ReviewEmptyChangesBanner(scope = state.selectedScope)
                } else {
                    val density = LocalDensity.current
                    val textMeasurer = rememberTextMeasurer()

                    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
                        val viewportWidthDp = (maxWidth.value - 32f).coerceAtLeast(200f)
                        val loadedDetail = (state.fileState as? DiffFileLoadState.Loaded)?.detail
                        val virtualItems = remember(loadedDetail, state.collapsedHunkIds, state.reviewComments) {
                            if (loadedDetail == null) {
                                emptyList()
                            } else {
                                buildDiffVirtualItems(
                                    detail = loadedDetail,
                                    collapsedHunkIds = state.collapsedHunkIds,
                                    commentsForHunk = viewModel::commentsFor,
                                )
                            }
                        }

                        // Precompute per-hunk shared ScrollState and accurately measured uniform bounded row width.
                        val hunkScrollStates = remember(loadedDetail?.summary?.path, loadedDetail?.hunks) {
                            loadedDetail?.hunks?.associate { it.id to ScrollState(0) }.orEmpty()
                        }
                        val hunkRowWidthsDp = remember(loadedDetail?.summary?.path, loadedDetail?.hunks, viewportWidthDp, density) {
                            loadedDetail?.hunks?.associate { hunk ->
                                val candidates = selectDiffMeasurementCandidates(hunk.lines)
                                var maxPx = 0
                                for (candidate in candidates) {
                                    val px = textMeasurer.measure(
                                        text = candidate,
                                        style = GoatTokens.MonoStyle,
                                        maxLines = 1,
                                        softWrap = false,
                                    ).size.width
                                    if (px > maxPx) maxPx = px
                                }
                                val measuredCodeDp = with(density) { maxPx.toDp().value }
                                hunk.id to computeDiffHunkRowWidthDp(
                                    viewportWidthDp = viewportWidthDp,
                                    maxCodeWidthDp = measuredCodeDp,
                                    gutterAndPaddingDp = DIFF_GUTTER_AND_PADDING_DP,
                                )
                            }.orEmpty()
                        }

                        LazyColumn(
                            contentPadding = PaddingValues(16.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            item(key = "diff-files-header") {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(bottom = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = "Changed files (${loadedSnap.reviewedFiles}/${loadedSnap.totalFiles} reviewed)",
                                        style = MaterialTheme.typography.titleMedium.copy(
                                            fontFeatureSettings = GoatTokens.TabularFontFeature,
                                        ),
                                        color = colors.foregroundMuted,
                                    )
                                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                        Text("+${loadedSnap.totalAdditions}", style = GoatTokens.TabularNumericStyle, color = colors.diffAddForeground)
                                        Text("-${loadedSnap.totalDeletions}", style = GoatTokens.TabularNumericStyle, color = colors.diffRemoveForeground)
                                    }
                                }
                            }
                            if (state.filteredFiles.isEmpty()) {
                                item(key = "diff-empty-filter") {
                                    GoatStateCard(
                                        icon = Icons.Rounded.Code,
                                        headline = "No files match filter",
                                        detail = "Reset search or review filters to show all ${loadedSnap.totalFiles} files.",
                                        primaryLabel = "Reset filters",
                                        onPrimaryClick = viewModel::resetFilters,
                                    )
                                }
                            } else {
                                val filtered = state.filteredFiles
                                itemsIndexed(filtered, key = { _, file -> "file:${file.path}" }) { index, file ->
                                    DiffFileRowCard(
                                        file = file,
                                        selected = state.selectedFilePath == file.path,
                                        isFirst = index == 0,
                                        isLast = index == filtered.lastIndex,
                                        onSelect = { viewModel.loadFile(file.path) },
                                        onToggleReviewed = { viewModel.toggleReviewed(file.path) },
                                    )
                                }
                            }

                            item(key = "diff-section-spacer") {
                                Spacer(modifier = Modifier.height(14.dp))
                            }

                            // PHIL-04 invariant toolbar silhouette: stays pinned whenever a file is selected,
                            // dimming controls in place while loading, failed, binary, or empty.
                            val activePath = state.selectedFilePath
                            if (activePath != null) {
                                val hasInteractiveHunks = loadedDetail != null &&
                                    !loadedDetail.summary.isBinary &&
                                    loadedDetail.hunks.isNotEmpty()
                                item(key = "hunks-toolbar") {
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(bottom = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        Text(
                                            text = activePath,
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f),
                                        )
                                        OutlinedButton(
                                            onClick = { viewModel.setAllHunksExpanded(state.areAllHunksCollapsed) },
                                            enabled = hasInteractiveHunks,
                                            shape = RoundedCornerShape(12.dp),
                                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text(
                                                text = if (state.areAllHunksCollapsed) stringResource(R.string.rich_details_expand) else stringResource(R.string.rich_details_collapse),
                                                color = if (hasInteractiveHunks) colors.foreground else colors.foregroundTertiary,
                                            )
                                        }
                                        OutlinedButton(
                                            onClick = {
                                                viewModel.copySelectedFileDiff()?.let { text ->
                                                    clipboard.setText(AnnotatedString(text))
                                                }
                                            },
                                            enabled = hasInteractiveHunks,
                                            shape = RoundedCornerShape(12.dp),
                                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text(
                                                text = stringResource(R.string.library_rn_4d9a7f5bf6e64c38),
                                                color = if (hasInteractiveHunks) colors.foreground else colors.foregroundTertiary,
                                            )
                                        }
                                    }
                                }
                            }

                            when (val fState = state.fileState) {
                                is DiffFileLoadState.Idle -> Unit
                                is DiffFileLoadState.Loading -> {
                                    item(key = "hunks-loading") {
                                        GoatStateCard(
                                            icon = Icons.Rounded.Code,
                                            headline = "Loading file hunks",
                                            detail = state.selectedFilePath.orEmpty(),
                                            isLoading = true,
                                        )
                                    }
                                }
                                is DiffFileLoadState.Failed -> {
                                    item(key = "hunks-error") {
                                        GoatStateCard(
                                            icon = Icons.Rounded.Warning,
                                            headline = "Could not load file diff",
                                            detail = fState.message,
                                            primaryLabel = stringResource(R.string.library_rn_1c79d42e902ff431),
                                            onPrimaryClick = { state.selectedFilePath?.let(viewModel::loadFile) },
                                        )
                                    }
                                }
                                is DiffFileLoadState.Loaded -> {
                                    val detail = fState.detail
                                    if (detail.summary.isBinary) {
                                        item(key = "binary-notice") {
                                            GoatStateCard(
                                                icon = Icons.Rounded.Warning,
                                                headline = "Binary file diff unavailable",
                                                detail = "Binary files cannot be rendered safely as unified text hunks.",
                                            )
                                        }
                                    } else {
                                        if (detail.summary.isTruncated || detail.truncationReason != null) {
                                            item(key = "truncation-banner") {
                                                GoatFeedbackBanner(
                                                    message = detail.truncationReason
                                                        ?: "Diff output was truncated to protect mobile responsiveness.",
                                                    isWarning = true,
                                                    modifier = Modifier.padding(top = 6.dp),
                                                )
                                            }
                                        }
                                        items(
                                            items = virtualItems,
                                            key = { it.stableKey },
                                            contentType = { item ->
                                                when (item) {
                                                    is DiffVirtualItem.HunkHeader -> "diff-hunk-header"
                                                    is DiffVirtualItem.CodeLine -> "diff-code-line"
                                                    is DiffVirtualItem.ReviewComment -> "diff-review-comment"
                                                }
                                            },
                                        ) { item ->
                                            when (item) {
                                                is DiffVirtualItem.HunkHeader -> DiffHunkHeaderRow(
                                                    hunk = item.hunk,
                                                    collapsed = item.collapsed,
                                                    hasBody = item.hasBody,
                                                    onToggleCollapse = { viewModel.toggleHunkExpanded(item.hunk.id) },
                                                    onCopyHunk = {
                                                        val copied = viewModel.copyHunk(item.hunk)
                                                        clipboard.setText(AnnotatedString(copied))
                                                    },
                                                )
                                                is DiffVirtualItem.CodeLine -> DiffCodeLineRow(
                                                    line = item.line,
                                                    renderedText = item.renderedText,
                                                    isContinuationChunk = item.isContinuationChunk,
                                                    sharedRowWidth = (hunkRowWidthsDp[item.hunkId] ?: viewportWidthDp).dp,
                                                    horizontalScrollState = hunkScrollStates[item.hunkId] ?: remember(item.hunkId) { ScrollState(0) },
                                                    isLastInHunk = item.isLastInHunk,
                                                    onClick = {
                                                        val target = DiffLineCommentTarget(
                                                            filePath = detail.summary.path,
                                                            line = item.line,
                                                        )
                                                        commentTarget = target
                                                        commentDraft = ""
                                                        ReviewCommentSelectionStore.set(
                                                            ActiveReviewCommentSelection(
                                                                target = target,
                                                                filePath = detail.summary.path,
                                                                scopeTitle = headerTitle,
                                                                scopeId = reviewWireScopeId(state.selectedScope),
                                                            ),
                                                        )
                                                        showCommentSheet = true
                                                    },
                                                )
                                                is DiffVirtualItem.ReviewComment -> DiffHunkCommentRow(
                                                    comment = item.comment,
                                                    isFirstInGroup = item.isFirstInGroup,
                                                    isLastInHunk = item.isLastInHunk,
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if (showCommentSheet) {
        ReviewAddCommentModalSheet(
            target = commentTarget,
            commentText = commentDraft,
            onCommentTextChange = { commentDraft = it },
            filePathFallback = state.selectedFilePath,
            scopeTitleFallback = headerTitle,
            allowGeneralComment = true,
            onDismiss = {
                showCommentSheet = false
                commentTarget = null
                commentDraft = ""
                ReviewCommentSelectionStore.clear()
            },
            onSubmit = {
                val activeTarget = commentTarget
                val trimmed = commentDraft.trim()
                if (trimmed.isNotEmpty()) {
                    val inlineHandler = if (activeTarget != null) onSubmitReviewComment else null
                    viewModel.submitReviewComment(activeTarget, trimmed, postToLinkedPr = inlineHandler == null)
                    if (activeTarget != null && inlineHandler != null) inlineHandler(activeTarget, trimmed)
                }
                showCommentSheet = false
                commentTarget = null
                commentDraft = ""
            },
        )
    }
}
