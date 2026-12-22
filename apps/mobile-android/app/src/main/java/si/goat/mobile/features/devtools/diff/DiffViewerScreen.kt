package si.goat.mobile.features.devtools.diff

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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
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
    onSubmitReviewComment: ((DiffLineCommentTarget, String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val pasteScope = rememberCoroutineScope()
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

    val hunkActions = rememberGitHunkActions(coreClient, resolvedEnvironmentId, threadId, onApplied = viewModel::refresh)
    val hunkActionState = hunkActions?.uiState?.collectAsStateWithLifecycle()?.value ?: GitHunkUiState()

    var gitStatus by remember(resolvedEnvironmentId, threadId) { mutableStateOf<GitThreadStatusSnapshot?>(null) }
    var searchVisible by remember { mutableStateOf(false) }
    var showCommentSheet by remember { mutableStateOf(false) }
    var commentTarget by remember { mutableStateOf<DiffLineCommentTarget?>(null) }
    var commentDraft by remember { mutableStateOf("") }
    var commentAttachments by remember { mutableStateOf<List<ReviewCommentImageAttachment>>(emptyList()) }
    var commentAttachmentError by remember { mutableStateOf<String?>(null) }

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
        state.reviewFilter, searchVisible, state.wordWrap, snap?.turns, state.selectedFilePath,
        filesGroupTitle, searchFilesLabel, addCommentLabel, refreshLabel,
    ) {
        buildReviewSectionMenuItems(
            selectedScope = state.selectedScope,
            selectedRunId = state.selectedRunId,
            selectedCommitSha = state.selectedCommitSha,
            commits = state.commits,
            turns = snap?.turns.orEmpty(),
            reviewFilter = state.reviewFilter,
            searchVisible = searchVisible,
            wordWrap = state.wordWrap,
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
            onAddComment = {
                commentTarget = null
                commentDraft = ""
                commentAttachments = emptyList()
                commentAttachmentError = null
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
            onRefresh = viewModel::refresh,
        )
    }

    val gitMenuItems = remember(gitStatus, onOpenGitOverview, commitLabel, reviewChangesLabel, moreLabel) {
        buildReviewGitControlsMenuItems(
            status = gitStatus,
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

        if (hunkActions != null) {
            GitHunkFeedback(hunkActions, hunkActionState, Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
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
                            val virtualItems = remember(loadedDetail, state.collapsedHunkIds, state.reviewComments, state.wordWrap) {
                                if (loadedDetail == null) {
                                    emptyList()
                                } else {
                                    buildDiffVirtualItems(
                                        detail = loadedDetail,
                                        collapsedHunkIds = state.collapsedHunkIds,
                                        wordWrap = state.wordWrap,
                                        commentsForHunk = viewModel::commentsFor,
                                    )
                                }
                            }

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
                                                        contentDescription = if (state.wordWrap) "Disable word wrap" else "Enable word wrap",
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
                                                    is DiffVirtualItem.HunkHeader -> Column {
                                                        DiffHunkHeaderRow(
                                                            hunk = item.hunk,
                                                            collapsed = item.collapsed,
                                                            hasBody = item.hasBody,
                                                            onToggleCollapse = { viewModel.toggleHunkExpanded(item.hunk.id) },
                                                            onCopyHunk = {
                                                                val copied = viewModel.copyHunk(item.hunk)
                                                                clipboard.setText(AnnotatedString(copied))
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
                                                        onClick = {
                                                            val target = DiffLineCommentTarget(
                                                                filePath = detail.summary.path,
                                                                line = item.line,
                                                            )
                                                            commentTarget = target
                                                            commentDraft = ""
                                                            commentAttachments = emptyList()
                                                            commentAttachmentError = null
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
    }

    if (showCommentSheet) {
        ReviewAddCommentModalSheet(
            target = commentTarget,
            commentText = commentDraft,
            onCommentTextChange = { commentDraft = it },
            filePathFallback = state.selectedFilePath,
            scopeTitleFallback = headerTitle,
            allowGeneralComment = true,
            attachments = commentAttachments,
            attachmentError = commentAttachmentError,
            onPasteImageFromClipboard = {
                val snapshot = commentAttachments
                pasteScope.launch {
                    val pasted = withContext(Dispatchers.IO) {
                        val payloads = ReviewCommentPasteLogic.readClipboardImagePayloads(context)
                        ReviewCommentPasteLogic.pasteImages(snapshot, payloads) { name, bytes ->
                            ReviewCommentPasteLogic.persistTempImage(context, name, bytes)
                        }
                    }
                    if (showCommentSheet) {
                        commentAttachments = pasted.attachments
                        commentAttachmentError = pasted.errorMessage
                    }
                }
            },
            onRemoveAttachment = { id ->
                commentAttachments = commentAttachments.filterNot { it.id == id }
                commentAttachmentError = null
            },
            onDismiss = {
                showCommentSheet = false
                commentTarget = null
                commentDraft = ""
                commentAttachments = emptyList()
                commentAttachmentError = null
                ReviewCommentSelectionStore.clear()
            },
            onSubmit = {
                val activeTarget = commentTarget
                val trimmed = commentDraft.trim()
                val activeAttachments = commentAttachments
                if (trimmed.isNotEmpty() || activeAttachments.isNotEmpty()) {
                    viewModel.submitReviewComment(
                        target = activeTarget,
                        commentBody = trimmed,
                        postToLinkedPr = onSubmitReviewComment == null,
                        onAcceptedInlineComment = onSubmitReviewComment,
                        attachments = activeAttachments,
                    )
                }
                showCommentSheet = false
                commentTarget = null
                commentDraft = ""
                commentAttachments = emptyList()
                commentAttachmentError = null
            },
        )
    }
}
