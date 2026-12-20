package si.goat.mobile.features.pullrequests.detail

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.pullrequests.files.PullRequestFilesStateHolder
import si.goat.mobile.features.pullrequests.files.pullRequestFilesSectionItems
import androidx.compose.material3.HorizontalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pullrequests.data.PullRequestAction
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestMergeMethod
import si.goat.mobile.features.pullrequests.data.PullRequestReactionContent
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateMethod
import si.goat.mobile.features.pullrequests.ui.PullRequestCardGroup
import si.goat.mobile.features.pullrequests.ui.PullRequestToolbarClearance
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun DetailTabHeader(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    onSelectTab: (PullRequestDetailTab) -> Unit,
    onSelectStatusAction: (PullRequestAction) -> Unit,
    onCopyBranch: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val availableStatusActions = remember(state.detail, state.actionBusy, state.permissions) {
        PullRequestActionsLogic.STATUS_ACTIONS.filter(state::isActionAvailable)
    }
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        PullRequestIdentitySection(
            pr = pr,
            availableStatusActions = availableStatusActions,
            onSelectStatusAction = onSelectStatusAction,
            onCopyBranch = onCopyBranch,
        )
        PullRequestSegmentedControl(
            selectedTab = state.selectedTab,
            showGuide = state.guidesEnabled,
            onSelect = onSelectTab,
        )
    }
}

/**
 * Overview tab LazyColumn (RN `PullRequestRouteScreen.tsx:121-159, 340-368`).
 */
@Composable
internal fun OverviewTabContent(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    descriptionExpanded: Boolean,
    onDescriptionExpandedChange: (Boolean) -> Unit,
    canDrawReviewers: Boolean,
    canDrawLabels: Boolean,
    canDrawThread: Boolean,
    canDrawLayer: (Int) -> Boolean,
    listState: LazyListState,
    filesSection: PullRequestFilesStateHolder?,
    filesJumpPending: Boolean,
    onFilesJumpHandled: () -> Unit,
    onSelectTab: (PullRequestDetailTab) -> Unit,
    onSelectStatusAction: (PullRequestAction) -> Unit,
    onCopyBranch: (String) -> Unit,
    onOpenLayer: (Int) -> Unit,
    onOpenReviewers: () -> Unit,
    onOpenLabels: () -> Unit,
    onSelectAgentEvent: (String) -> Unit,
    onApproveWorkflows: () -> Unit,
    onUpdateBranch: (PullRequestUpdateMethod) -> Unit,
    onSelectMergeMethod: (PullRequestMergeMethod) -> Unit,
    onPerformImmediateAction: (PullRequestAction) -> Unit,
    onConfirmMerge: (PullRequestAction, PullRequestMergeMethod?) -> Unit,
    onRetryStack: () -> Unit,
    onTaskToggle: (Int, Boolean) -> Unit,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
    onOpenUrl: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val shownReactions = remember(state.activity?.reactions, state.pendingReactions) {
        PullRequestReactionsLogic.applyPending(state.activity?.reactions.orEmpty(), state.pendingReactions)
    }
    val filesState = filesSection?.uiState?.collectAsStateWithLifecycle()?.value
    // The toolbar's Changed files button scrolls here (RN jumpToFiles, PullRequestRouteScreen.tsx:317-331).
    val filesHeaderIndex = if (state.stack != null) 5 else 4
    LaunchedEffect(filesJumpPending, filesState != null) {
        if (filesJumpPending && filesState != null) {
            listState.animateScrollToItem(filesHeaderIndex)
            onFilesJumpHandled()
        }
    }
    // Sections are 20dp apart; the file rows below them sit flush, as one list (RN overview list).
    val section = Modifier.padding(top = 20.dp)
    LazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = PullRequestToolbarClearance),
    ) {
        item(key = "header") {
            DetailTabHeader(
                state = state,
                pr = pr,
                onSelectTab = onSelectTab,
                onSelectStatusAction = onSelectStatusAction,
                onCopyBranch = onCopyBranch,
            )
        }
        if (state.stack != null) {
            item(key = "stack") {
                PullRequestStackCard(
                    modifier = section,
                    currentNumber = pr.number,
                    stack = state.stack,
                    isFresh = state.stackFresh,
                    canOpenLayer = canDrawLayer,
                    onOpenLayer = onOpenLayer,
                )
            }
        }
        item(key = "status-group") {
            PullRequestCardGroup(section) {
                PullRequestChecksRow(
                    state = state,
                    pr = pr,
                    canDrawThread = canDrawThread,
                    onSelectAgentEvent = onSelectAgentEvent,
                    onApproveWorkflows = onApproveWorkflows,
                    onOpenUrl = onOpenUrl,
                )
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                PullRequestReviewersRow(
                    state = state,
                    pr = pr,
                    activity = state.activity,
                    canDrawReviewers = canDrawReviewers,
                    onOpenReviewers = onOpenReviewers,
                    onOpenUrl = onOpenUrl,
                )
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                PullRequestBranchRow(
                    state = state,
                    pr = pr,
                    canDrawThread = canDrawThread,
                    onUpdateBranch = onUpdateBranch,
                    onSelectAgentEvent = onSelectAgentEvent,
                )
                PullRequestMergeControls(
                    state = state,
                    pr = pr,
                    onSelectMethod = onSelectMergeMethod,
                    onPerformImmediateAction = onPerformImmediateAction,
                    onConfirmMerge = onConfirmMerge,
                    onRetryStack = onRetryStack,
                )
            }
        }
        item(key = "labels") {
            PullRequestLabelsSection(
                modifier = section,
                pr = pr,
                canEdit = state.permissions.canWrite,
                canDrawLabels = canDrawLabels,
                onEditLabels = onOpenLabels,
            )
        }
        item(key = "description") {
            PullRequestDescriptionSection(
                modifier = section,
                markdown = state.effectiveDescriptionBody,
                provider = pr.provider,
                changeRequestUrl = pr.url,
                expanded = descriptionExpanded,
                onExpandedChange = onDescriptionExpandedChange,
                onTaskToggle = if (state.permissions.canEditChangeRequest) onTaskToggle else null,
                onOpenUrl = onOpenUrl,
                footer = {
                    if (state.activity != null) {
                        PullRequestReactionsRow(
                            reactions = shownReactions,
                            canReact = state.permissions.canReact,
                            onToggle = onToggleReaction,
                        )
                    }
                },
            )
        }
        if (filesSection != null && filesState != null) {
            pullRequestFilesSectionItems(target = state.target, state = filesState, holder = filesSection)
        }
    }
}

/** RN `pullRequestLink.ts:copyPullRequestLink` using Android system clipboard. */
internal fun copyToClipboard(context: Context, text: String) {
    val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    manager.setPrimaryClip(ClipData.newPlainText("Pull request link", text))
}

/** RN `pullRequestLink.ts:sharePullRequestLink` using Android system share sheet. */
internal fun sharePullRequestLink(context: Context, pr: PullRequestDetail) {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_SUBJECT, pr.title)
        putExtra(Intent.EXTRA_TEXT, pr.url)
    }
    runCatching {
        context.startActivity(Intent.createChooser(send, "Share\u2026").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}

internal fun openExternalUrl(context: Context, url: String) {
    runCatching {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
