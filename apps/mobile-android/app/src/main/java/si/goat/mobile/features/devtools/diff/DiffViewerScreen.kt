package si.goat.mobile.features.devtools.diff

import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.designsystem.l10n.diffCopy
import si.goat.mobile.designsystem.theme.GoatLayout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.draw.clip
import androidx.compose.material.icons.rounded.Close
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.clickable
import si.goat.mobile.features.threads.detail.ThreadDraftStore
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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.WrapText
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.git.GitHunkActionRow
import si.goat.mobile.features.git.GitHunkFeedback
import si.goat.mobile.features.git.GitHunkRequest
import si.goat.mobile.features.git.GitHunkUiState
import si.goat.mobile.features.git.GitThreadStatusSnapshot
import si.goat.mobile.features.git.hunkActionsFor
import si.goat.mobile.features.git.rememberGitHunkActions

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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DiffViewerScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    initialScope: DiffScope = DiffScope.WORKING_TREE,
    modifier: Modifier = Modifier,
    environmentId: String? = null,
    onOpenGitOverview: (() -> Unit)? = null,
    /** The unsent messages of the threads: a review comment is added here and only sent from the composer. */
    draftStore: ThreadDraftStore? = null,
    /** The turn to open, for a link from its changes; it replaces [initialScope]. */
    turnRunId: String? = null,
) {
    val colors = GoatTheme.colors
    val clipboard = rememberBoundedClipboard()
    val storeHolder: DiffViewerDestinationStoreHolder = viewModel()
    val openedRunId = turnRunId?.trim()?.takeIf { it.isNotEmpty() }
    val openedScope = if (openedRunId != null) DiffScope.TURN else initialScope
    val destinationKey = "diff:${coreClient::class.java.name}:${environmentId.orEmpty()}:${threadId.orEmpty()}:${openedScope.name}:${openedRunId.orEmpty()}"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            DiffViewerViewModel.factory(
                threadId = threadId,
                initialScope = openedScope,
                initialRunId = openedRunId,
                coreClient = coreClient,
                environmentId = environmentId,
                draftStore = draftStore,
            ),
        )[DiffViewerViewModel::class.java]
    }
    viewModel.attachClient(coreClient)
    viewModel.attachDraftStore(draftStore)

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

    val hunkActions = rememberGitHunkActions(coreClient, resolvedEnvironmentId, threadId, onApplied = viewModel::refresh)
    val hunkActionState = hunkActions?.uiState?.collectAsStateWithLifecycle()?.value ?: GitHunkUiState()

    var gitStatus by remember(resolvedEnvironmentId, threadId) { mutableStateOf<GitThreadStatusSnapshot?>(null) }
    var searchVisible by remember { mutableStateOf(false) }
    var showCommentSheet by remember { mutableStateOf(false) }
    var commentTarget by remember { mutableStateOf<DiffLineCommentTarget?>(null) }
    var commentDraft by remember { mutableStateOf("") }
    var commentError by remember { mutableStateOf<String?>(null) }
    val commentImages = rememberReviewCommentImages(coreClient, draftStore)
    val openCommentSheet: (DiffLineCommentTarget?) -> Unit = { target ->
        commentTarget = target
        commentDraft = ""
        commentError = null
        commentImages.clear()
        ReviewCommentSelectionStore.set(
            ActiveReviewCommentSelection(
                target = target,
                filePath = target?.filePath ?: state.selectedFilePath,
                scopeTitle = reviewScopeTitle(state.selectedScope),
                scopeId = reviewWireScopeId(state.selectedScope),
            ),
        )
        showCommentSheet = true
    }
    val closeCommentSheet: () -> Unit = {
        showCommentSheet = false
        commentTarget = null
        commentDraft = ""
        commentError = null
        commentImages.clear()
        ReviewCommentSelectionStore.clear()
        viewModel.clearCommentRange()
    }

    LaunchedEffect(viewModel) {
        if (state.snapshotState is DiffViewerLoadState.Idle) {
            viewModel.load()
        }
        viewModel.followFileFilter()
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
    val tr = diffCopy()
    val headerTitle = tr(reviewScopeTitle(state.selectedScope))
    val countsAllFiles = state.hiddenTestFileCount == 0
    val additions = if (countsAllFiles) snap?.totalAdditions ?: 0 else state.shownFiles.sumOf { it.additions }
    val deletions = if (countsAllFiles) snap?.totalDeletions ?: 0 else state.shownFiles.sumOf { it.deletions }
    val pendingComments = state.reviewComments.size
    val headerSubtitle = buildString {
        append("+$additions · -$deletions")
        if (pendingComments > 0) {
            append(" · ").append(tr(if (pendingComments == 1) "1 comment" else "$pendingComments comments"))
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
        state.reviewFilter, searchVisible, state.wordWrap, state.hideTestFiles, snap?.turns, state.selectedFilePath,
        filesGroupTitle, searchFilesLabel, addCommentLabel, refreshLabel, tr,
    ) {
        buildReviewSectionMenuItems(
            tr = tr,
            selectedScope = state.selectedScope,
            selectedRunId = state.selectedRunId,
            selectedCommitSha = state.selectedCommitSha,
            commits = state.commits,
            turns = snap?.turns.orEmpty(),
            reviewFilter = state.reviewFilter,
            searchVisible = searchVisible,
            wordWrap = state.wordWrap,
            hideTestFiles = state.hideTestFiles,
            filesGroupTitle = filesGroupTitle,
            searchFilesLabel = searchFilesLabel,
            addCommentLabel = addCommentLabel,
            refreshLabel = refreshLabel,
            onSelectScope = viewModel::selectScope,
            onSelectTurn = viewModel::selectTurn,
            onSelectCommit = viewModel::selectCommit,
            onSelectReviewFilter = viewModel::selectReviewFilter,
            onToggleSearch = {
                if (searchVisible) viewModel.updateSearchQuery("")
                searchVisible = !searchVisible
            },
            onToggleWordWrap = viewModel::toggleWordWrap,
            onToggleHideTestFiles = viewModel::toggleHideTestFiles,
            onAddComment = { openCommentSheet(null) },
            onRefresh = viewModel::refresh,
        )
    }

    val gitMenuItems = remember(gitStatus, onOpenGitOverview, commitLabel, reviewChangesLabel, moreLabel, tr) {
        buildReviewGitControlsMenuItems(
            status = gitStatus,
            tr = tr,
            commitLabel = commitLabel,
            reviewChangesLabel = reviewChangesLabel,
            moreLabel = moreLabel,
            onRefreshReview = viewModel::refresh,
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
                    placeholder = tr("Filter changed files"),
                    onQueryChange = viewModel::updateSearchQuery,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }

        if (state.actionBannerMessage != null) {
            GoatFeedbackBanner(
                message = tr.message(state.actionBannerMessage.orEmpty()),
                onDismiss = viewModel::dismissActionBanner,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }

        if (hunkActions != null) {
            GitHunkFeedback(hunkActions, hunkActionState, Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
        }

        when (val snapState = state.snapshotState) {
            is DiffViewerLoadState.Idle, is DiffViewerLoadState.Loading -> {
                Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Code,
                        headline = tr("Loading unified diff"),
                        detail = tr("Reading changed files for ${reviewScopeTitle(state.selectedScope)}."),
                        isLoading = true,
                    )
                }
            }
            is DiffViewerLoadState.Failed -> {
                Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Warning,
                        headline = tr("Review unavailable"),
                        detail = tr.message(snapState.message),
                        primaryLabel = stringResource(R.string.library_rn_1c79d42e902ff431),
                        onPrimaryClick = viewModel::load,
                    )
                }
            }
            is DiffViewerLoadState.Loaded -> {
                val loadedSnap = snapState.snapshot
                PullToRefreshBox(
                    isRefreshing = state.isRefreshing,
                    onRefresh = viewModel::refresh,
                    modifier = Modifier.fillMaxSize(),
                ) {
                    if (loadedSnap.files.isEmpty()) {
                        Column(
                            modifier = Modifier
                                .fillMaxSize()
                                .verticalScroll(rememberScrollState()),
                        ) {
                            ReviewEmptyChangesBanner(scope = state.selectedScope)
                        }
                    } else {
                        val density = LocalDensity.current
                        val textMeasurer = rememberTextMeasurer()

                        BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
                            val viewportWidthDp = (maxWidth.value - 32f).coerceAtLeast(200f)
                            val loadedDetail = (state.fileState as? DiffFileLoadState.Loaded)?.detail
                            val gaps = remember(loadedDetail, state.fileLines, state.revealedContext) {
                                diffContextGaps(loadedDetail?.hunks.orEmpty(), state.fileLines, state.revealedContext)
                            }
                            val lineStyles = rememberDiffLineStyles(loadedDetail, gaps)
                            val virtualItems = remember(loadedDetail, state.collapsedHunkIds, state.reviewComments, state.wordWrap, gaps) {
                                if (loadedDetail == null) {
                                    emptyList()
                                } else {
                                    buildDiffVirtualItems(
                                        detail = loadedDetail,
                                        collapsedHunkIds = state.collapsedHunkIds,
                                        wordWrap = state.wordWrap,
                                        gaps = gaps,
                                        commentsForHunk = viewModel::commentsFor,
                                    )
                                }
                            }

                            val commentLineIndex = remember(loadedDetail) {
                                state.commentLines.withIndex().associate { (index, line) -> line to index }
                            }

                            val hunkScrollStates = remember(loadedDetail?.summary?.path, loadedDetail?.hunks) {
                                loadedDetail?.hunks?.associate { it.id to ScrollState(0) }.orEmpty()
                            }
                            val hunkRowWidthsDp = remember(loadedDetail?.summary?.path, loadedDetail?.hunks, viewportWidthDp, density, gaps) {
                                loadedDetail?.hunks?.withIndex()?.associate { (index, hunk) ->
                                    val around = gaps.flatMap {
                                        if (it.index == index) it.linesBeforeNext else if (it.index == index + 1) it.linesAfterPrevious else emptyList()
                                    }
                                    val candidates = selectDiffMeasurementCandidates(hunk.lines + around)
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
                                // The range bar floats over the end of the list: 48dp high with 18dp around it.
                                contentPadding = PaddingValues(16.dp, 16.dp, 16.dp, if (state.rangeSelection == null) 16.dp else 84.dp),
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
                                            text = reviewedFilesLabel(state, tr),
                                            style = MaterialTheme.typography.titleMedium.copy(
                                                fontFeatureSettings = GoatTokens.TabularFontFeature,
                                            ),
                                            color = colors.foregroundMuted,
                                        )
                                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                            Text("+$additions", style = GoatTokens.TabularNumericStyle, color = colors.diffAddForeground)
                                            Text("-$deletions", style = GoatTokens.TabularNumericStyle, color = colors.diffRemoveForeground)
                                        }
                                    }
                                }
                                if (state.filteredFiles.isEmpty()) {
                                    item(key = "diff-empty-filter") {
                                        GoatStateCard(
                                            icon = Icons.Rounded.Code,
                                            headline = tr("No files match filter"),
                                            detail = tr("Reset search or review filters to show all ${loadedSnap.totalFiles} files."),
                                            primaryLabel = tr("Reset filters"),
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
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                        ) {
                                            Text(
                                                text = activePath,
                                                style = MaterialTheme.typography.titleMedium,
                                                color = colors.foreground,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                                modifier = Modifier.weight(1f),
                                            )
                                            Surface(
                                                shape = RoundedCornerShape(12.dp),
                                                color = if (state.wordWrap) colors.primary else colors.card,
                                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                            ) {
                                                IconButton(
                                                    onClick = viewModel::toggleWordWrap,
                                                    enabled = hasInteractiveHunks,
                                                    modifier = Modifier
                                                        .size(GoatTokens.MinTouchTarget)
                                                        .semantics { selected = state.wordWrap },
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.AutoMirrored.Rounded.WrapText,
                                                        contentDescription = stringResource(if (state.wordWrap) R.string.label_wrap_off else R.string.label_wrap_on),
                                                        tint = when {
                                                            !hasInteractiveHunks -> colors.foregroundTertiary
                                                            state.wordWrap -> colors.onPrimary
                                                            else -> colors.foreground
                                                        },
                                                        modifier = Modifier.size(18.dp),
                                                    )
                                                }
                                            }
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
                                                        clipboard.copy(text)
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
                                                headline = tr("Loading file hunks"),
                                                detail = state.selectedFilePath.orEmpty(),
                                                isLoading = true,
                                            )
                                        }
                                    }
                                    is DiffFileLoadState.Failed -> {
                                        item(key = "hunks-error") {
                                            GoatStateCard(
                                                icon = Icons.Rounded.Warning,
                                                headline = tr("Could not load file diff"),
                                                detail = tr.message(fState.message),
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
                                                    headline = tr("Binary file diff unavailable"),
                                                    detail = tr("Binary files cannot be rendered safely as unified text hunks."),
                                                )
                                            }
                                        } else {
                                            if (detail.summary.isTruncated || detail.truncationReason != null) {
                                                item(key = "truncation-banner") {
                                                    GoatFeedbackBanner(
                                                        message = tr.message(
                                                            detail.truncationReason
                                                                ?: "Diff output was truncated to protect mobile responsiveness.",
                                                        ),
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
                                                        is DiffVirtualItem.ContextGap -> "diff-context-gap"
                                                    }
                                                },
                                            ) { item ->
                                                when (item) {
                                                    is DiffVirtualItem.HunkHeader -> Column {
                                                        DiffHunkHeaderRow(
                                                            hunk = item.hunk,
                                                            collapsed = item.collapsed,
                                                            hasBody = item.hasBody,
                                                            onToggleCollapse = { viewModel.toggleHunkExpanded(item.hunk.id) },
                                                            onCopyHunk = {
                                                                val copied = viewModel.copyHunk(item.hunk)
                                                                clipboard.copy(copied)
                                                            },
                                                        )
                                                        val actions = hunkActionsFor(loadedSnap.scope, detail)
                                                        if (hunkActions != null && item.hasBody && actions.isNotEmpty()) {
                                                            GitHunkActionRow(actions, isBusy = hunkActionState.isBusy || state.isRefreshing) { action ->
                                                                hunkActions.request(GitHunkRequest(action, loadedSnap.scope, detail.summary.path, item.hunk))
                                                            }
                                                        }
                                                    }
                                                    is DiffVirtualItem.CodeLine -> DiffCodeLineRow(
                                                        line = item.line,
                                                        renderedText = item.renderedText,
                                                        isContinuationChunk = item.isContinuationChunk,
                                                        sharedRowWidth = (hunkRowWidthsDp[item.hunkId] ?: viewportWidthDp).dp,
                                                        horizontalScrollState = hunkScrollStates[item.hunkId] ?: remember(item.hunkId) { ScrollState(0) },
                                                        isLastInHunk = item.isLastInHunk,
                                                        wordWrap = state.wordWrap,
                                                        style = lineStyles[item.line],
                                                        textStart = item.textStart,
                                                        selected = state.rangeSelection?.indices?.let { range ->
                                                            commentLineIndex[DiffCommentLine(item.hunkId, item.line)]?.let { it in range }
                                                        } == true,
                                                        onClick = if (item.isRevealedContext) null else {
                                                            { viewModel.tapCommentLine(item.hunkId, item.line)?.let(openCommentSheet) }
                                                        },
                                                        onLongClick = { viewModel.startCommentRange(item.hunkId, item.line) },
                                                    )
                                                    is DiffVirtualItem.ContextGap -> DiffContextGapRow(
                                                        item.gap, onReveal = { after, before -> viewModel.revealContext(item.gap.index, after, before) },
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

                            if (state.rangeSelection != null) {
                                DiffRangeActionBar(
                                    range = state.rangeTarget,
                                    onComment = openCommentSheet,
                                    onClear = viewModel::clearCommentRange,
                                    modifier = Modifier.align(Alignment.BottomCenter),
                                )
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
            attachments = commentImages.attachments,
            attachmentError = commentImages.errorMessage ?: commentError,
            isAddingImage = commentImages.isAdding,
            onPasteImageFromClipboard = commentImages::paste,
            onAddImage = commentImages::pick,
            onRemoveAttachment = commentImages::remove,
            onDismiss = closeCommentSheet,
            onSubmit = {
                if (viewModel.addReviewCommentToDraft(commentTarget, commentDraft, commentImages.attachments)) {
                    closeCommentSheet()
                } else {
                    // The sheet stays open with what was typed.
                    commentError = viewModel.uiState.value.actionBannerMessage
                }
            },
        )
    }
}

/**
 * RN `ReviewSelectionActionBar` (ReviewSheet.tsx:213-265): says what a started range still needs, or opens the comment.
 */
@Composable
private fun DiffRangeActionBar(
    range: DiffLineCommentTarget?,
    onComment: (DiffLineCommentTarget) -> Unit,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 18.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(
            modifier = Modifier
                .weight(1f)
                .heightIn(min = GoatLayout.MinTouchTarget)
                .clip(CircleShape)
                .background(colors.primary)
                .then(if (range != null) Modifier.clickable(role = Role.Button) { onComment(range) } else Modifier)
                .padding(horizontal = 20.dp),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = diffCopy()(if (range != null) "Comment on ${range.rangeLabel}" else "Select range end"),
                style = MaterialTheme.typography.labelLarge,
                color = colors.onPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Box(
            modifier = Modifier
                .size(GoatLayout.MinTouchTarget)
                .clip(CircleShape)
                .background(colors.primary)
                .clickable(role = Role.Button, onClick = onClear),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.label_clear_selection), tint = colors.onPrimary, modifier = Modifier.size(18.dp))
        }
    }
}

private fun reviewedFilesLabel(state: DiffViewerUiState, tr: (String) -> String): String {
    val files = state.shownFiles
    val hidden = when (val count = state.hiddenTestFileCount) {
        0 -> ""
        1 -> " · " + tr("1 test hidden")
        else -> " · " + tr("$count tests hidden")
    }
    return tr("Changed files (${files.count { it.reviewed }}/${files.size} reviewed)") + hidden
}
