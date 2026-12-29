package si.goat.mobile.features.prs.files

import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Key of the section's first list item, where the toolbar's Changed files button scrolls to. */
const val PULL_REQUEST_FILES_HEADER_KEY = "files-header"

/**
 * The changed-files section of the pull request Overview, loaded once per detail refresh (RN
 * `usePullRequestFilesSection`, PullRequestFiles.tsx:323-426, refreshed with the detail at
 * PullRequestRouteScreen.tsx:302-316).
 */
@Composable
fun rememberPullRequestFilesSection(
    target: PullRequestTarget,
    coreClient: GoatCoreClient,
    refreshGeneration: Int,
): PullRequestFilesStateHolder {
    val holder = rememberRetained(retainedKey("PullRequestFilesSection", coreClient, target)) { retainedScope ->
        PullRequestFilesStateHolder(
            target = target,
            commit = null,
            coreClient = coreClient,
            scope = retainedScope,
            includeBreakdown = true,
        )
    }
    LaunchedEffect(holder, refreshGeneration) { holder.loadFor(refreshGeneration) }
    return holder
}

/**
 * The section as rows of the Overview list: a header (heading, file count, change breakdown, diff stats and the
 * test-file filter), one row per file with its viewed state, and the footer. RN's overview is one list and the
 * section hands it rows (PullRequestFiles.tsx:323-326, PullRequestRouteScreen.tsx:707-714).
 */
internal fun LazyListScope.pullRequestFilesSectionItems(
    target: PullRequestTarget,
    state: PullRequestFilesUiState,
    holder: PullRequestFilesStateHolder,
) {
    item(key = PULL_REQUEST_FILES_HEADER_KEY) {
        Column(Modifier.fillMaxWidth().padding(top = 32.dp)) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = GoatTheme.colors.divider)
            FilesSectionHeader(state = state, onToggleHideTestFiles = holder::toggleHideTestFiles)
            NoVisibleFilesContent(state = state, onShowAllFiles = holder::showAllFiles)
        }
    }
    if (state.unavailableMessage != null) return
    if (state.isLoading) {
        items(state.loadingRowCount, key = { "files-loading:$it" }) { index -> FileRowSkeleton(index = index) }
    } else {
        val files = (state.parsed as? PullRequestParsedDiff.Files)?.files.orEmpty()
        items(files, key = { "file:${it.path}" }) { file ->
            val navigator = LocalGoatNavigator.current
            val route = PullRequestRoutes.file(target, file.path)
            PullRequestFileRow(
                file = file,
                viewed = state.isViewed(file.path),
                directory = fileDirectory(file.path).ifEmpty { null },
                enabled = navigator.canDraw(route),
                onClick = { navigator.navigate(route) },
                onToggleViewed = { holder.toggleViewed(file.path) },
            )
        }
    }
    item(key = "files-footer") {
        FilesFooterContent(state = state, onLoadMore = holder::loadMore, onRetry = holder::retry)
    }
}

@Composable
private fun FilesSectionHeader(state: PullRequestFilesUiState, onToggleHideTestFiles: () -> Unit) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    if (state.unavailableMessage != null) {
        Text(
            text = state.unavailableMessage,
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(vertical = 24.dp),
        )
        return
    }
    if (state.error != null && state.parsed !is PullRequestParsedDiff.Files) {
        PullRequestEmptyState(title = tr("Couldn't load this ${state.terminology.singular}"), detail = state.error)
    }
    val files = state.parsed as? PullRequestParsedDiff.Files
    if (!state.isLoading && files == null) return
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 68.dp)
            .padding(vertical = 12.dp)
            .then(if (state.isLoading) Modifier.semantics { contentDescription = tr("Loading changed files") } else Modifier),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                text = tr("Changed files"),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            val caption = if (state.isLoading) {
                state.detail?.let { pr -> tr(if (pr.changedFiles == 1) tr("1 file") else tr("${pr.changedFiles} files")) }
            } else {
                state.summaryDescription?.let { translatedParts(it, tr) }
            }
            caption?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
            if (!state.isLoading) state.breakdown?.let { ChangeBreakdownLine(breakdown = it) }
        }
        val additions = files?.additions ?: state.detail?.additions
        val deletions = files?.deletions ?: state.detail?.deletions
        if (additions != null && deletions != null) {
            PullRequestDiffStats(additions = additions, deletions = deletions, compact = true)
        }
        FileFilterMenuButton(hideTestFiles = state.hideTestFiles, onToggle = onToggleHideTestFiles)
    }
}

/** [summary] joins its parts with a dot; each part is a phrase of its own. */
internal fun translatedParts(summary: String, tr: (String) -> String): String = summary.split(" · ").joinToString(" · ", transform = tr)
