package si.goat.mobile.features.devtools.diff

import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.automirrored.rounded.WrapText
import androidx.compose.material.icons.rounded.ArrowCircleDown
import androidx.compose.material.icons.rounded.ArrowCircleUp
import androidx.compose.material.icons.rounded.CheckCircleOutline
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.RateReview
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.designsystem.components.GoatMenuItem
import si.goat.mobile.designsystem.l10n.diffCopy
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.DiffCommitItem
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffTurnCheckpointItem
import si.goat.mobile.features.git.GitThreadStatusSnapshot

internal fun reviewScopeTitle(scope: DiffScope): String = when (scope) {
    DiffScope.WORKING_TREE -> "Working tree"
    DiffScope.STAGED -> "Staged"
    DiffScope.BRANCH_BASE -> "Branch base"
    DiffScope.TURN -> "Turn"
    DiffScope.COMMIT -> "Commit"
}

internal fun reviewWireScopeId(scope: DiffScope): String = when (scope) {
    DiffScope.WORKING_TREE -> "uncommitted"
    DiffScope.STAGED -> "staged"
    DiffScope.BRANCH_BASE -> "branch"
    DiffScope.TURN -> "turn"
    DiffScope.COMMIT -> "commit"
}

internal fun compactReviewGitStatus(status: GitThreadStatusSnapshot?, tr: (String) -> String): String {
    if (status == null) return tr("Clean")
    if (!status.isRepo) return tr("Not a repo")
    val parts = mutableListOf<String>()
    if (status.hasWorkingTreeChanges) {
        parts += tr("${status.workingTreeFiles.size} changed")
    } else if (status.aheadCount == 0 && status.behindCount == 0) {
        parts += tr("Clean")
    }
    if (status.aheadCount > 0) parts += tr("${status.aheadCount} ahead")
    if (status.behindCount > 0) parts += tr("${status.behindCount} behind")
    if (status.pr?.state == "open") parts += "PR #${status.pr.number}"
    return parts.joinToString(" · ")
}

private data class ReviewQuickActionSpec<A, B, C, D>(val first: A, val second: B, val third: C, val fourth: D)

internal fun buildReviewGitControlsMenuItems(
    status: GitThreadStatusSnapshot?,
    tr: (String) -> String,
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
        !isRepo -> ReviewQuickActionSpec(
            "Git unavailable",
            "This workspace is not a git repository.",
            Icons.AutoMirrored.Rounded.OpenInNew,
            false,
        )
        behindCount > 0 -> ReviewQuickActionSpec(
            "Pull",
            if (canWrite) "$behindCount behind" else "This connection cannot change source control.",
            Icons.Rounded.ArrowCircleDown,
            canWrite && onOpenGitOverview != null,
        )
        hasChanges -> ReviewQuickActionSpec(
            commitLabel,
            if (canWrite) "${status?.workingTreeFiles?.size ?: 0} changed" else "This connection cannot change source control.",
            Icons.Rounded.CheckCircleOutline,
            canWrite && onOpenGitOverview != null,
        )
        !hasUpstream && !hasPrimaryRemote -> ReviewQuickActionSpec(
            "Push",
            "Add an \"origin\" remote before pushing or creating a PR.",
            Icons.AutoMirrored.Rounded.OpenInNew,
            false,
        )
        aheadCount > 0 -> ReviewQuickActionSpec(
            "Push",
            if (canWrite) "$aheadCount ahead" else "This connection cannot change source control.",
            Icons.Rounded.ArrowCircleUp,
            canWrite && onOpenGitOverview != null,
        )
        else -> ReviewQuickActionSpec(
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
            subtitle = compactReviewGitStatus(status, tr),
            icon = Icons.AutoMirrored.Rounded.CallSplit,
            enabled = false,
            onClick = {},
        ),
        GoatMenuAction(
            id = "git-quick-action",
            title = tr(quickTitle),
            subtitle = tr(quickSubtitle),
            icon = quickIcon,
            enabled = quickEnabled,
            onClick = { onOpenGitOverview?.invoke() },
        ),
        GoatMenuAction(
            id = "git-review",
            title = reviewChangesLabel,
            subtitle = tr("Turn diffs and worktree changes"),
            icon = Icons.Rounded.RateReview,
            enabled = isRepo,
            onClick = onRefreshReview,
        ),
        GoatMenuAction(
            id = "git-more",
            title = moreLabel,
            subtitle = tr("Commit, files, branches"),
            icon = Icons.Rounded.MoreHoriz,
            enabled = onOpenGitOverview != null,
            onClick = { onOpenGitOverview?.invoke() },
        ),
    )
}

internal fun buildReviewSectionMenuItems(
    tr: (String) -> String,
    selectedScope: DiffScope,
    selectedRunId: String?,
    selectedCommitSha: String?,
    commits: List<DiffCommitItem>,
    turns: List<DiffTurnCheckpointItem>,
    reviewFilter: DiffReviewFilter,
    searchVisible: Boolean,
    wordWrap: Boolean,
    hideTestFiles: Boolean,
    filesGroupTitle: String,
    searchFilesLabel: String,
    addCommentLabel: String,
    refreshLabel: String,
    onSelectScope: (DiffScope) -> Unit,
    onSelectTurn: (String) -> Unit,
    onSelectCommit: (String) -> Unit,
    onSelectReviewFilter: (DiffReviewFilter) -> Unit,
    onToggleSearch: () -> Unit,
    onToggleWordWrap: () -> Unit,
    onToggleHideTestFiles: () -> Unit,
    onAddComment: () -> Unit,
    onRefresh: () -> Unit,
): List<GoatMenuItem> = buildList {
    add(
        GoatMenuGroup(
            id = "scopes",
            inline = true,
            items = DiffScope.entries.map { scope ->
                GoatMenuAction(
                    id = "scope:${scope.name}",
                    title = tr(reviewScopeTitle(scope)),
                    selected = scope == selectedScope,
                    onClick = { onSelectScope(scope) },
                )
            },
        ),
    )
    if (turns.isNotEmpty()) {
        add(
            GoatMenuGroup(
                id = "turns",
                title = tr("Turns"),
                inline = true,
                items = turns.mapNotNull { checkpoint ->
                    val runId = checkpoint.runId?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
                    GoatMenuAction(
                        id = "turn:$runId",
                        title = if (checkpoint.label == "Turn ${checkpoint.turn}") tr(checkpoint.label) else checkpoint.label,
                        selected = selectedScope == DiffScope.TURN && selectedRunId == runId,
                        onClick = { onSelectTurn(runId) },
                    )
                },
            ),
        )
    }
    if (commits.isNotEmpty()) {
        add(
            GoatMenuGroup(
                id = "commits",
                title = tr("Commits"),
                inline = true,
                items = commits.take(10).map { commit ->
                    val label = if (commit.subject.isNotBlank()) "${commit.shortSha} · ${commit.subject}" else commit.shortSha
                    GoatMenuAction(
                        id = "commit:${commit.sha}",
                        title = label,
                        selected = selectedScope == DiffScope.COMMIT && selectedCommitSha == commit.sha,
                        onClick = { onSelectCommit(commit.sha) },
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
                    title = tr(filter.label),
                    selected = filter == reviewFilter,
                    onClick = { onSelectReviewFilter(filter) },
                )
            } + GoatMenuAction(
                id = "hide-tests",
                title = tr("Hide test files"),
                icon = Icons.Rounded.FilterList,
                selected = hideTestFiles,
                onClick = onToggleHideTestFiles,
            ),
        ),
    )
    add(
        GoatMenuAction(
            id = "word-wrap",
            title = tr("Wrap lines"),
            icon = Icons.AutoMirrored.Rounded.WrapText,
            selected = wordWrap,
            onClick = onToggleWordWrap,
        ),
    )
    add(
        GoatMenuAction(
            id = "search-files",
            title = if (searchVisible) tr("Hide file search") else searchFilesLabel,
            icon = Icons.Rounded.Search,
            onClick = onToggleSearch,
        ),
    )
    add(
        GoatMenuAction(
            id = "add-comment",
            title = addCommentLabel,
            icon = Icons.Rounded.RateReview,
            onClick = onAddComment,
        ),
    )
    add(
        GoatMenuAction(
            id = "refresh",
            title = refreshLabel,
            icon = Icons.Rounded.Refresh,
            onClick = onRefresh,
        ),
    )
}

/**
 * RN empty review band (`ThreadReview--empty-no-review-diffs.png`): left-aligned bold `"No changes"`
 * + muted scope detail above a full-width hairline divider, leaving clean open canvas below.
 */
@Composable
fun ReviewEmptyChangesBanner(
    scope: DiffScope,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val detail = when (scope) {
        DiffScope.WORKING_TREE -> "Staged, unstaged, and untracked files"
        DiffScope.STAGED -> "No staged changes ready to commit"
        DiffScope.BRANCH_BASE -> "No changes relative to branch base"
        DiffScope.TURN -> "No file changes recorded for this turn"
        DiffScope.COMMIT -> "No file changes recorded for this commit"
    }
    Column(modifier = modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = stringResource(R.string.diff_no_changes),
                style = MaterialTheme.typography.titleMedium.copy(
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                ),
                color = colors.foreground,
            )
            Text(
                text = diffCopy()(detail),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }
        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.border)
    }
}
