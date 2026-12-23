package si.goat.mobile.features.git

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowCircleDown
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** The local branches, then the ones only the remote has, both narrowed by one search field. */
@Composable
internal fun GitBranchList(
    uiState: GitBranchesUiState,
    busy: Boolean,
    onSearch: (String) -> Unit,
    onCheckout: (GitBranchRef) -> Unit,
    onLoadMore: (GitRefKind) -> Unit,
) {
    GoatSearchField(
        query = uiState.query,
        placeholder = stringResource(R.string.b25_git_search_branches),
        onQueryChange = onSearch,
        modifier = Modifier.fillMaxWidth(),
    )
    BranchSection(
        title = stringResource(R.string.a8_git_existing_branches),
        branches = uiState.localBranches,
        note = when {
            uiState.branchesLoading -> R.string.a8_git_loading_branches
            uiState.query.isNotBlank() -> R.string.b25_git_no_matching_branches
            else -> R.string.a8_git_no_local_branches
        },
        uiState = uiState,
        busy = busy,
        onCheckout = onCheckout,
        onLoadMore = if (uiState.nextCursor != null) ({ onLoadMore(GitRefKind.LOCAL) }) else null,
        isLoadingMore = uiState.isFetchingNextPage,
    )
    BranchSection(
        title = stringResource(R.string.b25_git_remote_branches),
        branches = uiState.remoteBranches,
        note = when {
            uiState.isLoadingRemote -> R.string.a8_git_loading_branches
            uiState.query.isNotBlank() -> R.string.b25_git_no_matching_branches
            else -> R.string.b25_git_no_remote_branches
        },
        uiState = uiState,
        busy = busy,
        onCheckout = onCheckout,
        onLoadMore = if (uiState.remoteNextCursor != null) ({ onLoadMore(GitRefKind.REMOTE) }) else null,
        isLoadingMore = uiState.isLoadingRemote,
    )
}

@Composable
private fun BranchSection(
    title: String,
    branches: List<GitBranchRef>,
    note: Int,
    uiState: GitBranchesUiState,
    busy: Boolean,
    onCheckout: (GitBranchRef) -> Unit,
    onLoadMore: (() -> Unit)?,
    isLoadingMore: Boolean,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp).semantics { heading() },
        )
        if (branches.isEmpty()) {
            Text(
                text = stringResource(note),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp),
            )
        }
        branches.forEach { branch ->
            BranchRow(
                branch = branch,
                subtitle = uiState.branchSubtitle(branch).resolve(),
                enabled = uiState.canManageBranchRefs && !busy && !uiState.isBranchOccupiedElsewhere(branch),
                onClick = { onCheckout(branch) },
            )
        }
        if (onLoadMore != null) {
            GitSheetActionButton(
                label = stringResource(R.string.a8_git_load_more),
                icon = Icons.Rounded.ArrowCircleDown,
                tone = DomainButtonTone.Secondary,
                enabled = !isLoadingMore,
                loading = isLoadingMore,
                onClick = onLoadMore,
            )
        }
    }
}

@Composable
private fun BranchRow(branch: GitBranchRef, subtitle: String, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(18.dp),
        color = if (branch.current) colors.navSelectedIndicator else colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, if (branch.current) colors.foregroundMuted else colors.border),
        modifier = Modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.45f).semantics { selected = branch.current },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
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
    }
}
