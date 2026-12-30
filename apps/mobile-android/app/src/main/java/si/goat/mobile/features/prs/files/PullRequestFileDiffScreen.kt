package si.goat.mobile.features.prs.files

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.navigationBars
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewMode
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.detail.PullRequestActionToolbar
import si.goat.mobile.features.prs.detail.PullRequestDetailViewModel
import si.goat.mobile.features.prs.detail.PullRequestNewTaskDrafts
import si.goat.mobile.features.prs.ui.PullRequestCardHeader
import si.goat.mobile.features.prs.ui.PullRequestCircleButton
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.features.prs.ui.PullRequestMenuButton
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.rememberNewTaskFlow
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * `PullRequestFile` card route: shows the PR or commit diff with line selection, inline comments/drafts,
 * word-level diff highlighting, viewed toggles, test-file filter, word wrap, and stale-branch reload.
 *
 * Ports Android branch of apps/mobile/src/features/pull-requests/PullRequestRouteScreen.tsx:791-1334.
 */
@Composable
fun PullRequestFileDiffScreen(
    target: PullRequestTarget,
    path: String,
    commit: String?,
    focusLine: Int?,
    replacingDraftId: String?,
    coreClient: GoatCoreClient,
    drafts: PullRequestReviewDraftStore,
    modifier: Modifier = Modifier,
    /** The unsent thread drafts the agent helpers write into; null hides the thread link and the helpers. */
    threadDrafts: ThreadDraftStore? = null,
) {
    val scope = rememberCoroutineScope()
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val holder = rememberRetained(retainedKey("PullRequestFileDiffStateHolder", coreClient, target, commit, drafts)) { retainedScope ->
        PullRequestFileDiffStateHolder(
            target = target,
            initialPath = path,
            commit = commit,
            replacingDraftId = replacingDraftId,
            focusLine = focusLine,
            coreClient = coreClient,
            drafts = drafts,
            scope = retainedScope,
        )
    }
    LaunchedEffect(holder) { holder.load() }
    LaunchedEffect(path) { holder.jumpToPath(path) }
    val state by holder.uiState.collectAsStateWithLifecycle()

    val reviewRoute = PullRequestRoutes.review(target, PullRequestReviewMode.REVIEW)
    val commentRoute = PullRequestRoutes.review(target, PullRequestReviewMode.COMMENT)
    val filesRoute = PullRequestRoutes.files(target, commit)
    val canDrawReview = navigator.canDraw(reviewRoute)
    val canDrawComment = navigator.canDraw(commentRoute)
    val canDrawFiles = navigator.canDraw(filesRoute)

    fun openInlineComment(rowId: String? = state.selectedRowId) {
        val req = holder.selectedLineCommentRequest(rowId) ?: return
        val route = PullRequestRoutes.inlineComment(
            target = target,
            path = req.path,
            position = req.position,
            headSha = req.headSha,
            code = req.code,
            oldPath = req.oldPath,
            draftId = req.draftId,
        )
        if (navigator.canDraw(route)) {
            navigator.navigate(route)
        }
    }

    val canDrawInlineComment = state.selectedRow?.let { row ->
        val req = holder.selectedLineCommentRequest(row.id)
        req != null && navigator.canDraw(
            PullRequestRoutes.inlineComment(
                target = target,
                path = req.path,
                position = req.position,
                headSha = req.headSha,
                code = req.code,
                oldPath = req.oldPath,
                draftId = req.draftId,
            ),
        )
    } ?: navigator.canOpen(GoatRouteName.PullRequestInlineComment)

    val agent = threadDrafts?.let { stored ->
        rememberRetained(retainedKey("PullRequestFileAgent", coreClient, target)) { retainedScope ->
            PullRequestDetailViewModel(target, coreClient, stored, retainedScope, loadsOverview = false)
        }
    }

    PullRequestFileDiffContent(
        state = state,
        canDrawReview = canDrawReview,
        canDrawComment = canDrawComment,
        canDrawInlineComment = canDrawInlineComment,
        canDrawFiles = canDrawFiles,
        onBack = { navigator.goBack() },
        onToggleWordWrap = holder::toggleWordWrap,
        onToggleHideTestFiles = holder::toggleHideTestFiles,
        onShowAllFiles = holder::showAllFiles,
        onSubmitReview = { if (canDrawReview) navigator.navigate(reviewRoute) },
        onAddComment = { if (canDrawComment) navigator.navigate(commentRoute) },
        onCommentSelectedLine = { openInlineComment() },
        onCopySelectedLine = {
            state.selectedRow?.line?.content?.let { copyDiffLine(context, it) }
        },
        onReloadChanges = holder::reloadChanges,
        onPullRefresh = {
            holder.pullToRefresh()
            agent?.refresh()
        },
        onRetryRemaining = holder::retry,
        onVisibleFileChange = holder::setVisibleFileId,
        onTapLine = { rowId ->
            holder.selectRow(rowId)
            if (state.canCommentOnDiff) openInlineComment(rowId)
        },
        onLongPressLine = { rowId -> holder.selectRow(rowId) },
        onToggleFileCollapsed = holder::toggleFileCollapsed,
        onToggleFileViewed = holder::toggleViewedFile,
        onPressNotice = holder::loadWithheldFile,
        onPressCommentRow = { commentRow ->
            if (commentRow.discussionId != null) {
                val route = PullRequestRoutes.discussion(target, commentRow.discussionId)
                if (navigator.canDraw(route)) navigator.navigate(route)
            } else if (commentRow.draftId != null) {
                val draft = state.pendingDraftComments.firstOrNull { it.id == commentRow.draftId }
                if (draft != null) {
                    val route = PullRequestRoutes.inlineComment(
                        target = target,
                        path = draft.path,
                        position = draft.position,
                        headSha = draft.headSha,
                        code = draft.code,
                        oldPath = draft.oldPath,
                        draftId = draft.id,
                    )
                    if (navigator.canDraw(route)) navigator.navigate(route)
                }
            }
        },
        onOpenFilesSheet = { if (canDrawFiles) navigator.navigate(filesRoute) },
        modifier = modifier,
        agentToolbar = if (threadDrafts == null || agent == null) null else { toolbarModifier, whileLoading ->
            PullRequestFileAgentToolbar(
                agent = agent,
                filePath = state.visibleFile?.path,
                coreClient = coreClient,
                threadDrafts = threadDrafts,
                pendingReviewCount = state.pendingReviewCount,
                canDrawReview = canDrawReview,
                onOpenReview = { if (canDrawReview) navigator.navigate(reviewRoute) },
                onOpenFiles = { if (canDrawFiles) navigator.navigate(filesRoute) },
                modifier = toolbarModifier,
                whileLoading = whileLoading,
            )
        },
    )
}

/**
 * The thread link and AI helpers over one diff (RN PullRequestRouteScreen.tsx:1325-1331): the pull request screen's own
 * toolbar, with the file on screen added to the prompt. [whileLoading] stands in until the helpers know the pull request.
 */
@Composable
private fun PullRequestFileAgentToolbar(
    agent: PullRequestDetailViewModel,
    filePath: String?,
    coreClient: GoatCoreClient,
    threadDrafts: ThreadDraftStore,
    pendingReviewCount: Int,
    canDrawReview: Boolean,
    onOpenReview: () -> Unit,
    onOpenFiles: () -> Unit,
    whileLoading: @Composable () -> Unit,
    modifier: Modifier = Modifier,
) {
    val navigator = LocalGoatNavigator.current
    val newTasks = rememberNewTaskFlow(coreClient).store
    SideEffect {
        agent.attachDraftStore(threadDrafts)
        PullRequestNewTaskDrafts.attach(newTasks)
    }
    val state by agent.state.collectAsStateWithLifecycle()
    val newThread = remember(state.target) {
        GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(environmentId = state.target.environmentId, projectId = state.target.projectId)))
    }
    val canStartNewThread = navigator.canDraw(newThread)
    LaunchedEffect(agent, canStartNewThread) { agent.setCanStartNewThread(canStartNewThread) }

    if (state.detail == null) {
        whileLoading()
        return
    }
    PullRequestActionToolbar(
        state = state,
        pendingReviewCommentCount = pendingReviewCount,
        canDrawReview = canDrawReview,
        canDrawThread = navigator.canOpen(GoatRouteName.Thread),
        onOpenReview = onOpenReview,
        onSelectAgentEvent = { event ->
            val route = agent.selectAgentEvent(event, filePath)?.let { GoatRoute.Thread(it) }
            if (route != null && navigator.canDraw(route)) navigator.push(route)
        },
        onOpenFiles = onOpenFiles,
        modifier = modifier,
    )
    state.alert?.let { alert ->
        val colors = GoatTheme.colors
        AlertDialog(
            onDismissRequest = agent::dismissAlert,
            containerColor = colors.card,
            title = { Text(alert.title, style = MaterialTheme.typography.titleLarge, color = colors.foreground) },
            text = { Text(alert.message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
            confirmButton = {
                TextButton(onClick = agent::dismissAlert) {
                    Text(stringResource(R.string.action_ok), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                }
            },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PullRequestFileDiffContent(
    state: PullRequestFileDiffUiState,
    canDrawReview: Boolean,
    canDrawComment: Boolean,
    canDrawInlineComment: Boolean,
    canDrawFiles: Boolean,
    onBack: () -> Unit,
    onToggleWordWrap: () -> Unit,
    onToggleHideTestFiles: () -> Unit,
    onShowAllFiles: () -> Unit,
    onSubmitReview: () -> Unit,
    onAddComment: () -> Unit,
    onCommentSelectedLine: () -> Unit,
    onCopySelectedLine: () -> Unit,
    onReloadChanges: () -> Unit,
    onPullRefresh: () -> Unit,
    onRetryRemaining: () -> Unit,
    onVisibleFileChange: (String?) -> Unit,
    onTapLine: (String) -> Unit,
    onLongPressLine: (String) -> Unit,
    onToggleFileCollapsed: (String) -> Unit,
    onToggleFileViewed: (String) -> Unit,
    onPressNotice: (String) -> Unit,
    onPressCommentRow: (PullRequestDiffRow.Comment) -> Unit,
    onOpenFilesSheet: () -> Unit,
    modifier: Modifier = Modifier,
    agentToolbar: (@Composable (Modifier, @Composable () -> Unit) -> Unit)? = null,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val listState = rememberLazyListState()
    val filesById = remember(state.files) { state.files.associateBy { it.id } }

    val visibleRows = remember(state.rows, state.collapsedFileIds) {
        state.rows.filter { row ->
            row is PullRequestDiffRow.FileHeader || row.fileId !in state.collapsedFileIds
        }
    }

    LaunchedEffect(state.targetFile?.id, state.requestedPath, state.focusLine) {
        val targetId = state.targetFile?.id ?: return@LaunchedEffect
        val focusIndex = state.focusLine?.let { targetLine ->
            visibleRows.indexOfFirst { row ->
                row is PullRequestDiffRow.Line &&
                    row.fileId == targetId &&
                    (row.line.newLineNumber == targetLine || row.line.oldLineNumber == targetLine)
            }
        } ?: -1
        val index = if (focusIndex >= 0) {
            focusIndex
        } else {
            visibleRows.indexOfFirst { it is PullRequestDiffRow.FileHeader && it.fileId == targetId }
        }
        if (index >= 0) listState.scrollToItem(index)
    }

    LaunchedEffect(listState.firstVisibleItemIndex, visibleRows) {
        onVisibleFileChange(visibleRows.getOrNull(listState.firstVisibleItemIndex)?.fileId)
    }

    val menuItems = remember(
        state.wordWrap,
        state.hideTestFiles,
        state.permissions.verdicts,
        state.permissions.canComment,
        state.selectedRow,
        state.selectedFile,
        state.canCommentOnDiff,
        state.lineCommentLabel,
        canDrawReview,
        canDrawComment,
        canDrawInlineComment,
    ) {
        buildList {
            add(PullRequestMenuItem("word-wrap", tr("Word wrap"), checked = state.wordWrap))
            add(PullRequestMenuItem("hide-tests", tr("Hide test files"), checked = state.hideTestFiles))
            if (state.permissions.verdicts.isNotEmpty() && canDrawReview) {
                add(PullRequestMenuItem("submit-review", tr("Submit review")))
            }
            if (state.permissions.canComment && canDrawComment) {
                add(PullRequestMenuItem("comment-on-pr", tr("Add comment")))
            }
            if (state.selectedRow != null && state.selectedFile != null) {
                if (state.canCommentOnDiff && canDrawInlineComment) {
                    add(PullRequestMenuItem("comment", state.lineCommentLabel))
                }
                add(PullRequestMenuItem("copy", tr("Copy line")))
            }
        }
    }

    Box(modifier.fillMaxSize().background(colors.screen)) {
        Column(Modifier.fillMaxSize()) {
            PullRequestCardHeader(
                title = state.title,
                subtitle = state.headerSubtitle,
                onBack = onBack,
                actions = {
                    PullRequestMenuButton(
                        contentDescription = tr("Diff options"),
                        items = menuItems,
                        onSelect = { item ->
                            when (item.id) {
                                "word-wrap" -> onToggleWordWrap()
                                "hide-tests" -> onToggleHideTestFiles()
                                "submit-review" -> onSubmitReview()
                                "comment-on-pr" -> onAddComment()
                                "comment" -> onCommentSelectedLine()
                                "copy" -> onCopySelectedLine()
                            }
                        },
                    )
                },
            )

            DiffTopBanners(state = state, onReloadChanges = onReloadChanges)

            Column(
                Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius))
                    .background(colors.card),
            ) {
                when {
                    state.diffUnavailableMessage != null -> {
                        Text(
                            text = tr.message(state.diffUnavailableMessage),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(24.dp),
                        )
                    }
                    state.showInitialLoader -> {
                        Box(
                            Modifier.fillMaxSize().semantics { contentDescription = tr("Loading changes") },
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(
                                color = colors.foreground,
                                strokeWidth = 2.dp,
                                modifier = Modifier.size(28.dp),
                            )
                        }
                    }
                    state.diffError != null && visibleRows.isEmpty() -> {
                        PullRequestEmptyState(
                            title = tr("Couldn't load this ${state.terminology.singular}"),
                            detail = state.diffError,
                            actionLabel = tr("Retry"),
                            onAction = onRetryRemaining,
                        )
                    }
                    visibleRows.isNotEmpty() -> {
                        PullToRefreshBox(
                            isRefreshing = state.isRefreshing,
                            onRefresh = onPullRefresh,
                            modifier = Modifier.fillMaxSize(),
                        ) {
                        LazyColumn(
                            state = listState,
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(
                                bottom = 96.dp + WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding(),
                            ),
                        ) {
                            items(visibleRows, key = { "row:${it.id}" }) { row ->
                                when (row) {
                                    is PullRequestDiffRow.FileHeader -> DiffFileHeaderRow(
                                        file = row.file,
                                        collapsed = row.fileId in state.collapsedFileIds,
                                        viewed = state.isFileViewed(row.file.path),
                                        showViewedControl = state.canToggleFileViewedControl,
                                        onToggleCollapse = { onToggleFileCollapsed(row.fileId) },
                                        onToggleViewed = { onToggleFileViewed(row.fileId) },
                                    )
                                    is PullRequestDiffRow.FileNotice -> DiffFileNoticeRow(
                                        text = tr(row.text),
                                        actionable = row.actionable,
                                        onClick = { if (row.actionable) onPressNotice(row.filePath) },
                                    )
                                    is PullRequestDiffRow.Hunk -> DiffHunkRow(row)
                                    is PullRequestDiffRow.Line -> DiffCodeLineRow(
                                        reviewFile = filesById[row.fileId]?.reviewFile,
                                        line = row.line,
                                        selected = row.id == state.selectedRowId,
                                        wordWrap = state.wordWrap,
                                        onTap = { onTapLine(row.id) },
                                        onLongPress = { onLongPressLine(row.id) },
                                    )
                                    is PullRequestDiffRow.Comment -> DiffCommentCardRow(
                                        row = row,
                                        onClick = { onPressCommentRow(row) },
                                    )
                                }
                            }
                            if (state.nextCursor != null && state.isLoadingMore) {
                                item(key = "paging-loading") {
                                    Row(
                                        Modifier.fillMaxWidth().padding(vertical = 12.dp),
                                        horizontalArrangement = Arrangement.Center,
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        CircularProgressIndicator(
                                            color = colors.foregroundMuted,
                                            strokeWidth = 2.dp,
                                            modifier = Modifier.size(16.dp),
                                        )
                                        Spacer(Modifier.width(8.dp))
                                        Text(
                                            text = tr("Loading more files\u2026"),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                }
                            }
                            if (state.diffError != null && state.nextCursor != null) {
                                item(key = "paging-retry") {
                                    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                                        TextButton(
                                            onClick = onRetryRemaining,
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text(
                                                text = tr("Retry loading remaining files"),
                                                style = MaterialTheme.typography.labelLarge,
                                                color = colors.foreground,
                                            )
                                        }
                                    }
                                }
                            }
                            state.truncatedNotice?.let { notice ->
                                item(key = "truncated-notice") {
                                    Text(
                                        text = tr.message(notice),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.foregroundMuted,
                                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                                    )
                                }
                            }
                        }
                        }
                    }
                    state.hiddenTestFileCount > 0 -> {
                        PullRequestEmptyState(
                            title = tr("Only test files changed"),
                            detail = tr("Test files are hidden from this review."),
                            actionLabel = tr("Show test files"),
                            onAction = onShowAllFiles,
                        )
                    }
                    else -> {
                        PullRequestEmptyState(
                            title = tr("Diff unavailable"),
                            detail = tr("Open this ${state.terminology.singular} on its provider to view the changes."),
                        )
                    }
                }
            }
        }

        val showSubmitReview = state.pendingReviewCount > 0 && canDrawReview
        val diffToolbar: @Composable () -> Unit = {
            if (showSubmitReview || canDrawFiles) {
                DiffFloatingToolbar(
                    pendingReviewCount = if (showSubmitReview) state.pendingReviewCount else 0,
                    showFilesButton = canDrawFiles,
                    onSubmitReview = onSubmitReview,
                    onOpenFilesSheet = onOpenFilesSheet,
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .padding(bottom = 16.dp, start = 16.dp, end = 16.dp),
                )
            }
        }
        if (state.detail != null) {
            if (agentToolbar != null) agentToolbar(Modifier.align(Alignment.BottomCenter), diffToolbar) else diffToolbar()
        }
    }
}

@Composable
private fun DiffTopBanners(
    state: PullRequestFileDiffUiState,
    onReloadChanges: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    if (state.replacingDraftId != null) {
        Text(
            text = tr("Select a current line, then choose \u201CMove draft to this line\u201D from its menu."),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
        )
    }
    if (state.viewedError != null) {
        Text(
            text = tr.message(state.viewedError),
            style = MaterialTheme.typography.bodySmall,
            color = colors.danger,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
        )
    }
    if (state.staleDiff) {
        Row(
            Modifier
                .fillMaxWidth()
                .background(colors.warningSurface)
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = tr("The branch changed. Reload before adding line comments."),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            TextButton(
                onClick = onReloadChanges,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = tr("Reload changes"),
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
            }
        }
    }
}

@Composable
private fun DiffFloatingToolbar(
    pendingReviewCount: Int,
    showFilesButton: Boolean,
    onSubmitReview: () -> Unit,
    onOpenFilesSheet: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(50),
        color = colors.navSurface,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        shadowElevation = 4.dp,
        modifier = modifier,
    ) {
        Row(
            Modifier.padding(
                horizontal = if (pendingReviewCount > 0) 6.dp else 2.dp,
                vertical = 2.dp,
            ),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (pendingReviewCount > 0) {
                Button(
                    onClick = onSubmitReview,
                    shape = RoundedCornerShape(50),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                    modifier = Modifier.heightIn(min = 40.dp),
                ) {
                    Text(
                        text = tr("Submit review \u00B7 $pendingReviewCount"),
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
            if (showFilesButton) {
                PullRequestCircleButton(
                    icon = Icons.Rounded.Description,
                    contentDescription = tr("Changed files"),
                    onClick = onOpenFilesSheet,
                )
            }
        }
    }
}
